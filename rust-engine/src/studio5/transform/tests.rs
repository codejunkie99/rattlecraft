//! Tests of the commands: the pixels, all data that belongs to the document, and the errors.

use serde_json::{Value, json};

use super::free::Request;
use super::matrix::Mat3;
use super::resample::Options;
use super::*;
use crate::color_modes::SmartObjectData;
use crate::pro_tools::{BezierNode, VectorPath};
use crate::rt_core::color::Rgba8;
use crate::rt_core::color::{BitDepth, BlendMode};
use crate::rt_core::doc::{FillSpec, Guide, ShapeKind};
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio_pro3::{AlphaChannel, WebSlice};
use crate::studio5::Studio5State;
use crate::studio5::compositor::style::{EffectFill, LayerStyle, Stroke, StrokePosition};
use crate::studio5::deep::DeepBuffer;
use crate::text_engine::TypeLayerSpec;

const RED: Rgba8 = Rgba8 { r: 220, g: 30, b: 40, a: 255 };

/// The distance of the float pixels in [`full`] from the 8-bit level.
const BETWEEN: f32 = 0.3 / 255.0;

fn block(w: u32, h: u32, r: (u32, u32, u32, u32), v: u8) -> Mask8 {
    let mut m = Mask8::new(w, h, 0);
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            m.set(x, y, v);
        }
    }
    m
}

/// A 100 x 60 document with one of each kind of data. The mark is the box 20..40 x 10..20.
fn full() -> StudioSession {
    let mut s = StudioSession::new_blank("Größe", 100, 60, Rgba8::white());
    let mut l = Layer::new_raster(0, "Bild ü".as_bytes(), 20, 10, RED);
    (l.offset_x, l.offset_y) = (20, 10);
    l.has_mask = true;
    l.mask = block(100, 60, (20, 10, 40, 20), 255);
    l.effects.stroke_on = true;
    l.effects.stroke_width = 4;
    l.effects.drop_shadow_dx = -6;
    let id = s.doc.add_layer(l);
    let id = s.doc.layers[id].id;
    (s.bit_depth, s.doc.depth) = (BitDepth::U16, BitDepth::U16);
    // The colors are between two 8-bit levels, so the layer must keep its float pixels.
    let mut deep = DeepBuffer::from_surface(&s.doc.layers[1].pixels);
    std::sync::Arc::make_mut(&mut deep.rgba).chunks_exact_mut(4).for_each(|p| p[..3].iter_mut().for_each(|v| *v += BETWEEN));
    crate::studio5::deep::store(&mut s, id, deep).unwrap();
    s.hdr_buffers.insert(id, vec![0.5; 20 * 10 * 4]);
    s.vector_masks.insert(id, block(100, 60, (20, 10, 40, 20), 255));
    let mut style = LayerStyle::default();
    style.strokes.push(Stroke {
        enabled: true,
        size: 5.0,
        position: StrokePosition::default(),
        blend: BlendMode::Normal,
        opacity: 1.0,
        fill: EffectFill::Color([RED.r, RED.g, RED.b]),
    });
    s.v5.compositor.styles.insert(id, style);
    s.doc.has_selection = true;
    s.doc.selection = block(100, 60, (20, 10, 40, 20), 255);
    s.alpha_channels = vec![AlphaChannel { name: "Kanal é".into(), mask: block(100, 60, (20, 10, 40, 20), 200), visible: true, tint: RED }];
    let mut node = BezierNode::corner(20.0, 10.0);
    (node.out_dx, node.out_dy) = (8.0, 2.0);
    s.paths = vec![VectorPath { name: "Pfad".into(), nodes: vec![node, BezierNode::corner(40.0, 20.0)], closed: false }];
    s.active_path_idx = 0;
    s.doc.guides = vec![Guide { horizontal: true, pos_px: 10 }, Guide { horizontal: false, pos_px: 20 }];
    s.web_slices = vec![WebSlice { name: "a".into(), x: 20, y: 10, w: 20, h: 10 }];
    s
}

/// The box around the pixels with half of the value or more. A resampled edge is soft, and it
/// has half of its value at the exact position.
fn half(m: &Mask8) -> Option<(f64, f64, f64, f64)> {
    let mut hard = m.clone_mask();
    hard.data.iter_mut().for_each(|v| *v = if *v >= 100 { 255 } else { 0 });
    free::mask_bounds(&hard, 0)
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// Checks that all data of [`full`] is in the box `(x0, y0, x1, y1)`.
fn check(s: &StudioSession, size: (u32, u32), b: (i32, i32, i32, i32), what: &str) {
    assert_eq!((s.doc.w, s.doc.h), size, "{what}");
    let l = &s.doc.layers[1];
    let (w, h) = ((b.2 - b.0) as u32, (b.3 - b.1) as u32);
    assert_eq!((l.offset_x, l.offset_y, l.pixels.w, l.pixels.h), (b.0, b.1, w, h), "{what}: layer");
    assert_eq!(l.pixels.get_pixel(w / 2, h / 2), RED, "{what}: color");
    let d = &s.v5.deep.layers[&l.id];
    assert_eq!((d.w, d.h, d.rgba.len()), (w, h, (w * h * 4) as usize), "{what}: deep pixels");
    let fine = d.rgba[((h / 2 * w + w / 2) * 4) as usize];
    assert!((fine - (RED.r as f32 / 255.0 + BETWEEN)).abs() < 1e-4, "{what}: the deep pixels lost precision, {fine}");
    assert_eq!(s.hdr_buffers[&l.id].len(), (w * h * 4) as usize, "{what}: hdr pixels");
    let masks = [
        ("layer mask", &l.mask, 255),
        ("vector mask", &s.vector_masks[&l.id], 255),
        ("selection", &s.doc.selection, 255),
        ("channel", &s.alpha_channels[0].mask, 200),
    ];
    for (name, m, v) in masks {
        assert_eq!((m.w, m.h), size, "{what}: {name}");
        let (cx, cy) = (((b.0 + b.2) / 2) as u32, ((b.1 + b.3) / 2) as u32);
        assert!(m.get(cx, cy).abs_diff(v) <= 2, "{what}: {name}");
        let found = half(m).unwrap();
        let near = |a: f64, b: i32| (a - b as f64).abs() <= 1.0;
        assert!(near(found.0, b.0) && near(found.1, b.1) && near(found.2, b.2) && near(found.3, b.3), "{what}: {name} {found:?}");
    }
    let xs: Vec<f32> = s.paths[0].nodes.iter().map(|n| n.x).collect();
    let ys: Vec<f32> = s.paths[0].nodes.iter().map(|n| n.y).collect();
    let range = |v: &[f32]| (v[0].min(v[1]).round() as i32, v[0].max(v[1]).round() as i32);
    assert_eq!((range(&xs), range(&ys)), ((b.0, b.2), (b.1, b.3)), "{what}: path");
    let slice = &s.web_slices[0];
    assert_eq!((slice.x as i32, slice.y as i32, slice.w, slice.h), (b.0, b.1, w, h), "{what}: slice");
    for g in &s.doc.guides {
        let on_edge = if g.horizontal { [b.1, b.3] } else { [b.0, b.2] };
        assert!(on_edge.contains(&g.pos_px), "{what}: guide {g:?}");
    }
    assert_eq!((s.art_history_snap.w, s.art_history_snap.h), size, "{what}: history source");
    assert_eq!((s.composite_rgba().w, s.composite_rgba().h), size, "{what}: composite");
}

#[test]
fn all_data_follows_each_document_transform() {
    let cases: [(&str, Value, (u32, u32), (i32, i32, i32, i32)); 11] = [
        ("image.imageSize", json!({"width": 200, "height": 120}), (200, 120), (40, 20, 80, 40)),
        ("image.imageSize", json!({"width": 50}), (50, 30), (10, 5, 20, 10)),
        ("image.canvasSize", json!({"width": 120, "height": 80}), (120, 80), (30, 20, 50, 30)),
        ("image.canvasSize", json!({"width": 90, "height": 60, "ax": 2, "ay": 0}), (90, 60), (10, 10, 30, 20)),
        ("image.imageRotation.90CW", json!({}), (60, 100), (40, 20, 50, 40)),
        ("image.imageRotation.90CCW", json!({}), (60, 100), (10, 60, 20, 80)),
        ("image.imageRotation.180", json!({}), (100, 60), (60, 40, 80, 50)),
        ("image.imageRotation.flipHorizontal", json!({}), (100, 60), (60, 10, 80, 20)),
        ("image.imageRotation.flipVertical", json!({}), (100, 60), (20, 40, 40, 50)),
        ("image.crop", json!({"x": 10, "y": 5, "w": 50, "h": 40}), (50, 40), (10, 5, 30, 15)),
        ("image.cropToSelection", json!({}), (20, 10), (0, 0, 20, 10)),
    ];
    for (id, p, size, b) in cases {
        let mut s = full();
        let v = run(&mut s, id, p.clone());
        assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(size.0 as u64), Some(size.1 as u64)), "{id}: {v}");
        check(&s, size, b, &format!("{id} {p}"));
        assert!(s.dirty);
        // Undo restores the canvas and the layers.
        s.dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!((s.doc.w, s.doc.h, s.doc.layers[1].offset_x), (100, 60, 20), "{id}");
    }
}

#[test]
fn four_quarter_turns_of_the_document_give_the_same_bytes() {
    let mut s = full();
    let mut seed = 5u32;
    s.doc.layers[0].pixels.data.iter_mut().for_each(|v| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *v = (seed >> 24) as u8;
    });
    let before = s.doc.clone_doc();
    for _ in 0..4 {
        run(&mut s, "image.imageRotation.90CW", json!({}));
    }
    check(&s, (100, 60), (20, 10, 40, 20), "four turns");
    for (a, b) in before.layers.iter().zip(&s.doc.layers) {
        assert!(a.pixels.data == b.pixels.data && a.mask.data == b.mask.data);
    }
    assert_eq!(before.selection.data, s.doc.selection.data);
}

#[test]
fn an_interpolation_in_a_16_bit_document_makes_values_between_the_8_bit_levels() {
    let ramp = || {
        let mut s = StudioSession::new_blank("r", 8, 8, Rgba8::white());
        for (x, y) in (0..8).flat_map(|y| (0..8).map(move |x| (x, y))) {
            s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(x as u8, 0, 0, 255));
        }
        (s.bit_depth, s.doc.depth) = (BitDepth::U16, BitDepth::U16);
        s
    };
    // The values of the red channel that are not on an 8-bit level.
    let between = |s: &StudioSession| {
        let d = &s.v5.deep.layers[&s.doc.layers[0].id];
        assert_eq!((d.w, d.h), (s.doc.layers[0].pixels.w, s.doc.layers[0].pixels.h));
        d.rgba.chunks(4).filter(|p| (p[0] * 255.0 - (p[0] * 255.0).round()).abs() > 0.05).count()
    };
    let mut s = ramp();
    assert!(s.v5.deep.layers.is_empty());
    run(&mut s, "image.imageSize", json!({"width": 80, "height": 80, "method": "bilinear"}));
    assert_eq!(s.doc.layers[0].pixels.w, 80);
    assert!(between(&s) > 80 * 50, "{}", between(&s));
    let mut s = ramp();
    s.doc.has_selection = true;
    s.doc.selection = block(8, 8, (0, 0, 8, 8), 255);
    run(&mut s, "edit.freeTransform", json!({"scaleX": 4, "method": "bilinear"}));
    assert!(between(&s) > 0);
    // An exact move makes no new values.
    let mut s = ramp();
    run(&mut s, "image.imageRotation.90CW", json!({}));
    assert!(s.v5.deep.layers.is_empty());
}

#[test]
fn image_size_scales_styles_and_the_resolution() {
    let mut s = full();
    run(&mut s, "image.imageSize", json!({"width": 50, "unit": "percent", "resolution": 150.5}));
    let l = &s.doc.layers[1];
    assert_eq!((s.doc.w, s.doc.h, l.effects.stroke_width, l.effects.drop_shadow_dx), (50, 30, 2, -3));
    assert_eq!(s.v5.compositor.styles[&l.id].strokes[0].size, 2.5);
    assert_eq!((s.doc.ppi, resolution(&s)), (151, 150.5));
    let mut s = full();
    run(&mut s, "image.imageSize", json!({"width": 50, "scaleStyles": false}));
    assert_eq!(s.doc.layers[1].effects.stroke_width, 4);
    // Without resampling only the print size changes.
    let mut s = full();
    let v = run(&mut s, "image.imageSize", json!({"width": 2, "unit": "inches", "resample": false}));
    assert_eq!((v["resampled"].as_bool(), s.doc.w, resolution(&s)), (Some(false), 100, 50.0));
    assert_eq!(print_size(&s), (2.0, 1.2));
    // A new resolution alone keeps the print size.
    run(&mut s, "image.imageSize", json!({"resolution": 100}));
    assert_eq!((s.doc.w, s.doc.h, print_size(&s)), (200, 120, (2.0, 1.2)));
    run(&mut s, "image.imageSize", json!({"width": 5.08, "unit": "cm", "resolution": 50, "method": "lanczos3"}));
    assert_eq!((s.doc.w, s.doc.h), (100, 60));
}

#[test]
fn enlarge_and_reduce_returns_almost_the_original() {
    let mut s = StudioSession::new_blank("p", 160, 120, Rgba8::white());
    for y in 0..120 {
        for x in 0..160 {
            let v = |k: f32| (127.0 + 90.0 * ((x as f32 * 0.13 * k).sin() * (y as f32 * 0.09).cos())) as u8;
            s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(v(1.0), v(1.7), v(0.6), 255));
        }
    }
    let before = s.doc.layers[0].pixels.clone();
    for (method, limit) in [("bicubic", 45.0), ("lanczos3", 50.0), ("preserveDetails", 40.0), ("area", 50.0), ("automatic", 38.0)] {
        run(&mut s, "image.imageSize", json!({"width": 480, "height": 360, "method": method}));
        run(&mut s, "image.imageSize", json!({"width": 160, "height": 120, "method": method}));
        let sum: f64 = before.data.iter().zip(&s.doc.layers[0].pixels.data).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum();
        let psnr = 10.0 * (65025.0 / (sum / before.data.len() as f64).max(1e-9)).log10();
        println!("enlarge 3 times and reduce, {method}: {psnr:.1} dB");
        assert!(psnr > limit, "{method}: {psnr} dB");
        s.doc.layers[0].pixels = before.clone();
    }
}

#[test]
fn canvas_size_has_anchors_relative_sizes_and_a_color() {
    for (i, anchor) in ANCHORS.iter().enumerate() {
        let mut s = full();
        run(&mut s, "image.canvasSize", json!({"width": 20, "height": 10, "relative": true, "anchor": anchor}));
        let (x, y) = ((i as i32 % 3) * 10, (i as i32 / 3) * 5);
        check(&s, (120, 70), (20 + x, 10 + y, 40 + x, 20 + y), anchor);
    }
    let mut s = full();
    let blue = Rgba8::new(0, 0, 255, 255);
    run(&mut s, "image.canvasSize", json!({"width": 140, "height": 60, "extension": "color", "color": "#0000ff"}));
    let c = s.composite_output();
    assert_eq!((c.get_pixel(3, 3), c.get_pixel(136, 50), c.get_pixel(70, 50)), (blue, blue, Rgba8::white()));
    let mut s = full();
    run(&mut s, "image.canvasSize", json!({"width": 140}));
    assert_eq!(s.composite_output().get_pixel(3, 3).a, 0);
}

#[test]
fn crop_can_keep_the_pixels_and_reveal_all_shows_them_again() {
    let mut s = full();
    s.doc.has_selection = false;
    run(&mut s, "image.crop", json!({"x": 30, "y": 0, "w": 40, "h": 60, "deleteCropped": false}));
    assert_eq!((s.doc.w, s.doc.layers[0].pixels.w, s.doc.layers[0].offset_x), (40, 100, -30));
    let v = run(&mut s, "image.revealAll", json!({}));
    assert_eq!((v["changed"].as_bool(), s.doc.w, s.doc.layers[0].offset_x, s.doc.layers[1].offset_x), (Some(true), 100, 0, 20));
    assert_eq!(run(&mut s, "image.revealAll", json!({}))["changed"], json!(false));
    run(&mut s, "image.crop", json!({"x": 30, "y": 0, "w": 40, "h": 60}));
    assert_eq!((s.doc.layers[0].pixels.w, s.doc.layers[1].pixels.w), (40, 10));
    let mut s = full();
    s.doc.has_selection = false;
    run(&mut s, "image.crop", json!({"preset": "1:1"}));
    assert_eq!((s.doc.w, s.doc.h, s.doc.layers[1].offset_x), (60, 60, 0));
    run(&mut s, "image.crop", json!({"preset": "4x5in300"}));
    assert_eq!((s.doc.w, s.doc.h, resolution(&s)), (1200, 1500, 300.0));
    let mut s = full();
    run(&mut s, "image.crop", json!({"x": 20, "y": 10, "w": 40, "h": 20, "outWidth": 80, "resolution": 144}));
    assert_eq!((s.doc.w, s.doc.h, s.doc.ppi), (80, 40, 144));
}

#[test]
fn trim_removes_the_selected_sides() {
    let mut s = full();
    s.doc.layers[0].flags.visible = false;
    s.doc.layers[1].has_mask = false;
    s.doc.layers[1].effects.stroke_on = false;
    s.v5.compositor.styles.clear();
    s.vector_masks.clear();
    let v = run(&mut s.clone_for_test(), "image.trim", json!({}));
    assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(20), Some(10)), "{v}");
    let mut t = s.clone_for_test();
    let v = run(&mut t, "image.trim", json!({"top": false, "right": false}));
    assert_eq!((t.doc.w, t.doc.h, v["removed"]["left"].as_u64()), (80, 20, Some(20)));
    // A color border.
    let mut c = StudioSession::new_blank("c", 30, 30, Rgba8::new(10, 20, 30, 255));
    for i in 0..25 {
        c.doc.layers[0].pixels.set_pixel(12 + i % 5, 7 + i / 5, RED);
    }
    c.doc.layers[0].pixels.set_pixel(0, 5, Rgba8::new(12, 20, 30, 255));
    let mut d = c.clone_for_test();
    run(&mut d, "image.trim", json!({"basedOn": "topLeftColor", "tolerance": 3}));
    assert_eq!((d.doc.w, d.doc.h), (5, 5));
    let mut e = StudioSession::new_blank("e", 9, 9, Rgba8::transparent());
    assert_eq!(run(&mut e, "image.trim", json!({}))["ok"], json!(false));
    assert!(e.past.is_empty());
}

#[test]
fn arbitrary_turns_and_straighten_have_the_correct_geometry() {
    let mut s = full();
    run(&mut s, "image.imageRotation.arbitrary", json!({"angle": 30, "extension": "color", "color": [0, 255, 0]}));
    // 100 cos 30 + 60 sin 30 = 116.6, and 100 sin 30 + 60 cos 30 = 101.96.
    assert_eq!((s.doc.w, s.doc.h), (117, 102));
    let c = s.composite_output();
    assert_eq!((c.get_pixel(1, 1), c.get_pixel(58, 80)), (Rgba8::new(0, 255, 0, 255), Rgba8::white()));
    assert!(c.data.chunks(4).all(|p| p[3] >= 254), "the seam is transparent");
    // A line from (10, 10) to (90, 24) has the angle 9.93 degrees.
    let mut s = full();
    let v = run(&mut s, "image.straighten", json!({"x1": 10, "y1": 10, "x2": 90, "y2": 24}));
    assert!((v["angle"].as_f64().unwrap() + 9.926).abs() < 0.001, "{v}");
    let edge = s.doc.layers[0].pixels.clone();
    assert!(edge.data.chunks(4).all(|p| p[3] >= 250), "the crop has empty corners");
    assert_eq!(crop::straighten_angle((0.0, 0.0), (5.0, 100.0)).map(|a| (a * 100.0).round()), Some(286.0));
    assert_eq!(crop::straighten_angle((0.0, 0.0), (0.0, 0.0)), None);
}

#[test]
fn a_perspective_crop_makes_a_rectangle() {
    let mut s = StudioSession::new_blank("p", 200, 150, Rgba8::white());
    // Draw a tilted board with a red left half.
    let quad = [(40.0, 30.0), (160.0, 45.0), (150.0, 120.0), (50.0, 130.0)];
    let mut board = Surface::new(120, 90, Rgba8::new(0, 0, 200, 255));
    for y in 0..90 {
        for x in 0..60 {
            board.set_pixel(x, y, RED);
        }
    }
    let m = Mat3::quad_to_quad(&rect_quad(0.0, 0.0, 120.0, 90.0), &quad).unwrap();
    let p = warp::transform_surface(&board, &m, &warp::Window::canvas(200, 150), &Options::default()).unwrap();
    geometry::paste(&mut s.doc.layers[0].pixels, &p);
    run(&mut s, "image.perspectiveCrop", json!({"corners": quad.map(|p| [p.0, p.1]), "width": 120, "height": 90}));
    let l = &s.doc.layers[0];
    assert_eq!((s.doc.w, s.doc.h, l.pixels.w, l.pixels.h), (120, 90, 120, 90));
    for y in [5, 45, 85] {
        assert_eq!((l.pixels.get_pixel(50, y), l.pixels.get_pixel(70, y)), (RED, Rgba8::new(0, 0, 200, 255)));
    }
    // A photo of a rectangle gives its proportion: the focal length is 800 pixels.
    let view = |x: f64, y: f64| {
        let ((s1, c1), (s2, c2)) = (40f64.to_radians().sin_cos(), 20f64.to_radians().sin_cos());
        let (x, z) = (x * c1, x * s1);
        let (y, z) = (y * c2 - z * s2, 1000.0 + y * s2 + z * c2);
        (500.0 + 800.0 * x / z, 400.0 + 800.0 * y / z)
    };
    let q = [view(-150.0, -100.0), view(150.0, -100.0), view(150.0, 100.0), view(-150.0, 100.0)];
    let r = crop::rectangle_ratio(&q, (500.0, 400.0));
    assert!((r - 1.5).abs() < 1e-6, "{r}");
    assert!(s.dispatch("image.perspectiveCrop", &json!({})).unwrap_err().contains("corners"));
}

#[test]
fn free_transform_without_parameters_only_describes_the_target() {
    let mut s = full();
    s.doc.has_selection = false;
    let v = run(&mut s, "edit.freeTransform", json!({}));
    assert_eq!((v["changed"].as_bool(), v["x"].as_f64(), v["width"].as_f64()), (Some(false), Some(20.0), Some(20.0)), "{v}");
    assert!(s.past.is_empty() && !s.dirty);
}

#[test]
fn numeric_entry_sets_the_position_the_size_and_the_angle() {
    let mut s = full();
    s.doc.has_selection = false;
    let v = run(&mut s, "edit.freeTransform", json!({"x": 50, "y": 30, "w": 40, "h": 30, "reference": "center"}));
    check_box(&v, (30.0, 15.0, 40.0, 30.0));
    let l = &s.doc.layers[1];
    assert_eq!((l.offset_x, l.offset_y, l.pixels.w, l.pixels.h), (30, 15, 40, 30));
    assert!(l.pixels.data.chunks(4).all(|p| p == [RED.r, RED.g, RED.b, 255]));
    assert_eq!(half(&l.mask), Some((30.0, 15.0, 70.0, 45.0)));
    let v = run(&mut s, "edit.transform.rotate90CW", json!({"reference": "topLeft"}));
    check_box(&v, (0.0, 15.0, 30.0, 40.0));
    let v = run(&mut s, "edit.transform.scale", json!({"scaleX": 0.5, "reference": "left"}));
    check_box(&v, (0.0, 15.0, 15.0, 40.0));
}

fn check_box(v: &Value, b: (f64, f64, f64, f64)) {
    let g = |k: &str| v[k].as_f64().unwrap();
    let got = (g("x"), g("y"), g("width"), g("height"));
    assert!(
        (got.0 - b.0).abs() < 1e-3 && (got.1 - b.1).abs() < 1e-3 && (got.2 - b.2).abs() < 1e-3 && (got.3 - b.3).abs() < 1e-3,
        "{got:?} and not {b:?}"
    );
}

fn check_corners(v: &Value, want: Quad) {
    for (i, w) in want.iter().enumerate() {
        let got = (v["corners"][i][0].as_f64().unwrap(), v["corners"][i][1].as_f64().unwrap());
        assert!((got.0 - w.0).abs() < 1e-6 && (got.1 - w.1).abs() < 1e-6, "{v}");
    }
}

#[test]
fn quarter_turns_of_an_odd_layer_do_not_blur_or_drift() {
    let mut s = StudioSession::new_blank("q", 80, 80, Rgba8::white());
    let mut l = Layer::new_raster(0, b"odd", 21, 10, RED);
    l.pixels.set_pixel(3, 2, Rgba8::black());
    (l.offset_x, l.offset_y) = (30, 25);
    s.doc.add_layer(l);
    let before = s.doc.layers[1].pixels.clone();
    for i in 0..4 {
        let v = run(&mut s, "edit.transform.rotate90CW", json!({}));
        assert_eq!(v["exact"], json!(true), "{i}");
    }
    let l = &s.doc.layers[1];
    assert_eq!((l.offset_x, l.offset_y), (30, 25));
    assert_eq!(l.pixels.data, before.data);
    run(&mut s, "edit.transform.rotate90CW", json!({}));
    run(&mut s, "edit.transform.rotate90CCW", json!({}));
    assert_eq!((s.doc.layers[1].offset_x, s.doc.layers[1].pixels.data == before.data), (30, true));
}

#[test]
fn a_group_moves_with_its_children_and_linked_masks() {
    let mut s = full();
    s.doc.has_selection = false;
    let child = s.doc.layers[1].id;
    let mut g = Layer::new_raster(0, b"group", 1, 1, Rgba8::transparent());
    g.kind = LayerKind::Group;
    g.has_pixels = false;
    let i = s.doc.add_layer(g);
    let group = s.doc.layers[i].id;
    s.doc.layers[1].parent_id = group;
    let v = run(&mut s, "edit.freeTransform", json!({"tx": 7, "ty": 3}));
    assert_eq!(v["layers"], json!([child, group]));
    assert_eq!((s.doc.layers[1].offset_x, s.doc.layers[1].mask.get(27, 13), s.doc.layers[1].mask.get(26, 13)), (27, 255, 0));
    assert_eq!(s.vector_masks[&child].get(27, 13), 255);
    // Without the link the mask stays.
    s.doc.active_layer = 1;
    assert_eq!(run(&mut s, "edit.transform.toggleMaskLink", json!({}))["linked"], json!(false));
    run(&mut s, "edit.freeTransform", json!({"tx": -20}));
    assert_eq!((s.doc.layers[1].offset_x, s.doc.layers[1].mask.get(27, 13)), (7, 255));
    // The mask alone.
    run(&mut s, "edit.freeTransform", json!({"tx": 5, "target": "layerMask"}));
    assert_eq!((s.doc.layers[1].offset_x, s.doc.layers[1].mask.get(27, 13), s.doc.layers[1].mask.get(32, 13)), (7, 0, 255));
    // A copy of the group has new ids, and the children have the new parent.
    s.doc.active_layer = 2;
    let v = run(&mut s, "edit.freeTransform", json!({"tx": 1, "copy": true}));
    assert_eq!((s.doc.layers.len(), v["layers"].as_array().map(|a| a.len())), (5, Some(2)));
    assert_eq!(s.doc.layers[3].parent_id, s.doc.layers[4].id);
    assert!(s.doc.layers[4].id != group && s.vector_masks.contains_key(&s.doc.layers[3].id));
}

#[test]
fn selected_pixels_are_cut_moved_and_put_back() {
    let mut s = StudioSession::new_blank("s", 60, 40, Rgba8::new(0, 0, 255, 255));
    for y in 10..20 {
        for x in 10..20 {
            s.doc.layers[0].pixels.set_pixel(x, y, RED);
        }
    }
    s.doc.has_selection = true;
    s.doc.selection = block(60, 40, (10, 10, 20, 20), 255);
    // A soft edge on the left side.
    (10..20).for_each(|y| s.doc.selection.set(9, y, 128));
    run(&mut s, "edit.freeTransform", json!({"tx": 25, "ty": 5}));
    let l = &s.doc.layers[0];
    assert_eq!((l.pixels.w, l.pixels.h), (60, 40));
    assert_eq!((l.pixels.get_pixel(15, 15).a, l.pixels.get_pixel(40, 20), l.pixels.get_pixel(30, 5)), (0, RED, Rgba8::new(0, 0, 255, 255)));
    // Half of the blue edge moved, and half stayed.
    assert_eq!((l.pixels.get_pixel(9, 15).a, l.pixels.get_pixel(34, 20)), (127, Rgba8::new(0, 0, 255, 255)));
    assert_eq!((s.doc.selection.get(34, 20), s.doc.selection.get(35, 20), s.doc.selection.get(9, 15)), (128, 255, 0));
    // The layer becomes larger when the pixels move out of the canvas, so they are not lost.
    run(&mut s, "edit.freeTransform", json!({"tx": 40}));
    assert_eq!((s.doc.layers[0].pixels.w, s.doc.layers[0].pixels.get_pixel(80, 20)), (85, RED));
    // The outline moves without the pixels.
    let mut s = full();
    let before = s.doc.layers[1].pixels.data.clone();
    run(&mut s, "edit.freeTransform", json!({"tx": 10, "target": "selectionOutline"}));
    assert_eq!((free::mask_bounds(&s.doc.selection, 0), s.doc.layers[1].pixels.data == before), (Some((30.0, 10.0, 50.0, 20.0)), true));
    // The deep pixels follow the 8-bit pixels.
    let mut s = full();
    run(&mut s, "edit.freeTransform", json!({"tx": 3}));
    let l = &s.doc.layers[1];
    let d = &s.v5.deep.layers[&l.id];
    assert_eq!((d.w, d.h), (l.pixels.w, l.pixels.h));
    assert!(l.pixels.data.iter().zip(d.rgba.iter()).all(|(a, b)| (*a as f32 / 255.0 - b).abs() < 0.003));
}

#[test]
fn paths_and_shapes_change_their_points() {
    let mut s = full();
    run(&mut s, "edit.transform.scale", json!({"target": "path", "scaleX": 2, "scaleY": 2, "reference": "topLeft"}));
    let n = &s.paths[0].nodes;
    assert_eq!((n[0].out_dx, n[0].out_dy, n[1].x - n[0].x, n[1].y - n[0].y), (16.0, 4.0, 40.0, 20.0));
    s.doc.has_selection = false;
    let mut l = Layer::new_raster(0, b"shape", 1, 1, Rgba8::transparent());
    l.kind = LayerKind::Shape;
    l.has_pixels = false;
    (l.shape.kind, l.shape.x, l.shape.y, l.shape.w, l.shape.h, l.shape.stroke_width) = (ShapeKind::Rect, 10, 10, 30, 20, 2);
    let i = s.doc.add_layer(l);
    run(&mut s, "edit.transform.scale", json!({"scaleX": 2, "scaleY": 2, "reference": "topLeft"}));
    let q = s.doc.layers[i].shape;
    assert_eq!((q.x, q.y, q.w, q.h, q.stroke_width, s.doc.layers[i].kind), (10, 10, 60, 40, 4, LayerKind::Shape));
    run(&mut s, "edit.transform.rotate90CW", json!({}));
    assert_eq!((s.doc.layers[i].shape.w, s.doc.layers[i].shape.h), (40, 60));
    // A shape style has no angle, so this turn makes pixels.
    run(&mut s, "edit.transform.rotate", json!({"angle": 20}));
    assert_eq!((s.doc.layers[i].kind, s.doc.layers[i].has_pixels), (LayerKind::Raster, true));
}

#[test]
fn type_is_drawn_again_and_smart_objects_use_the_original() {
    let mut s = StudioSession::new_blank("t", 300, 120, Rgba8::white());
    let spec = TypeLayerSpec { text: "Größe".into(), size_px: 30.0, x: 20, y: 30, ..TypeLayerSpec::default() };
    let mut l = Layer::new_raster(0, b"type", 300, 120, Rgba8::transparent());
    l.kind = LayerKind::Text;
    crate::text_engine::rasterize_type_layer(&mut l.pixels, &spec);
    let i = s.doc.add_layer(l);
    let id = s.doc.layers[i].id;
    s.type_specs.insert(id, spec);
    run(&mut s, "image.imageSize", json!({"width": 600, "height": 240}));
    let matrix = |s: &StudioSession| crate::studio5::typography::model_of(s, id).unwrap().transform;
    let t = matrix(&s);
    assert!((t[0] - 2.0).abs() < 1e-3 && (t[3] - 2.0).abs() < 1e-3 && t[1].abs() < 1e-3, "{t:?}");
    run(&mut s, "edit.transform.rotate", json!({"angle": 10}));
    let t = matrix(&s);
    assert!((t[1].atan2(t[0]).to_degrees() - 10.0).abs() < 0.01 && (t[0].hypot(t[1]) - 2.0).abs() < 1e-3, "{t:?}");
    assert_eq!(s.doc.layers[i].kind, LayerKind::Text);

    // Ten small turns of a smart object give the same pixels as one turn.
    let mut original = Surface::new(60, 40, RED);
    (0..40).for_each(|y| original.set_pixel(30, y, Rgba8::black()));
    let make = || {
        let mut s = StudioSession::new_blank("o", 100, 100, Rgba8::white());
        let mut l = Layer::new_raster(0, b"smart", 1, 1, Rgba8::transparent());
        l.kind = LayerKind::SmartObject;
        l.pixels = original.clone();
        (l.offset_x, l.offset_y) = (20, 30);
        let i = s.doc.add_layer(l);
        s.smart_objects.insert(s.doc.layers[i].id, SmartObjectData::from_surface(original.clone()));
        s
    };
    let (mut a, mut b) = (make(), make());
    let r = Request { options: Options::new(Method::Bicubic), ..Request::default() };
    for _ in 0..10 {
        free::apply(&mut a, "Rotate", &Mat3::rotate_deg(4.0).about(50.0, 50.0), &r).unwrap();
    }
    free::apply(&mut b, "Rotate", &Mat3::rotate_deg(40.0).about(50.0, 50.0), &r).unwrap();
    let (p, q) = (&a.doc.layers[1], &b.doc.layers[1]);
    assert_eq!((p.offset_x, p.offset_y, p.pixels.w), (q.offset_x, q.offset_y, q.pixels.w));
    assert!(p.pixels.data.iter().zip(&q.pixels.data).all(|(a, b)| a.abs_diff(*b) <= 1));
}

#[test]
fn transform_again_repeats_the_last_transform_also_on_a_copy() {
    let mut s = full();
    s.doc.has_selection = false;
    assert!(s.dispatch("edit.transform.again", &json!({})).is_err());
    run(&mut s, "edit.freeTransform", json!({"tx": 5, "ty": 2}));
    run(&mut s, "edit.transform.again", json!({}));
    assert_eq!((s.doc.layers[1].offset_x, s.doc.layers[1].offset_y), (30, 14));
    run(&mut s, "edit.transform.againCopy", json!({}));
    run(&mut s, "edit.transform.againCopy", json!({}));
    assert_eq!(s.doc.layers.iter().map(|l| l.offset_x).collect::<Vec<_>>(), [0, 30, 35, 40]);
    // The last transform is available after an undo and in a new document.
    let snapshot = Studio5State::default();
    s.v5.restore_from(&snapshot);
    assert!(s.v5.transform.last.is_some());
}

#[test]
fn distort_and_perspective_move_the_corners() {
    let mut s = full();
    s.doc.has_selection = false;
    let v = run(&mut s, "edit.transform.distort", json!({"topLeftX": -5, "bottomRightY": 6}));
    check_corners(&v, [(15.0, 10.0), (40.0, 10.0), (40.0, 26.0), (20.0, 20.0)]);
    let l = &s.doc.layers[1];
    let at = |x: i32, y: i32| l.pixels.get_pixel((x - l.offset_x) as u32, (y - l.offset_y) as u32).a;
    assert_eq!((at(18, 11), at(38, 23), at(16, 18)), (255, 255, 0));
    let mut s = full();
    s.doc.has_selection = false;
    let v = run(&mut s, "edit.transform.perspective", json!({"vertical": 50}));
    check_corners(&v, [(25.0, 10.0), (35.0, 10.0), (40.0, 20.0), (20.0, 20.0)]);
    let bad = json!({"corners": [[0, 0], [10, 10], [10, 0], [0, 10]]});
    assert!(s.dispatch("edit.transform.distort", &bad).unwrap_err().contains("convex"));
}

#[test]
fn a_command_that_fails_changes_nothing() {
    let cases = [
        ("image.imageSize", json!({"width": 99999, "height": 10})),
        ("image.imageSize", json!({"width": "wide"})),
        ("image.imageSize", json!({"width": 10, "method": "magic"})),
        ("image.imageSize", json!({"resolution": 99999})),
        ("image.canvasSize", json!({"width": 20000})),
        ("image.canvasSize", json!({"width": -100, "relative": true})),
        ("image.canvasSize", json!({"width": 50, "anchor": "middle"})),
        ("image.crop", json!({"x": 500, "y": 0, "w": 10, "h": 10})),
        ("image.crop", json!({"x": 0, "y": 0, "w": 10, "h": 10, "outWidth": 16000, "outHeight": 99999})),
        ("image.straighten", json!({"x1": 1, "y1": 1, "x2": 1, "y2": 1})),
        ("image.straighten", json!({})),
        ("image.perspectiveCrop", json!({"corners": [[0, 0], [1, 1], [2, 2], [3, 3]]})),
        ("image.autoCropStraighten", json!({"output": "paper"})),
        ("edit.freeTransform", json!({"scaleX": 0})),
        ("edit.freeTransform", json!({"scaleX": 100, "scaleY": 100, "tx": 1, "target": "layers", "w": 60000})),
        ("edit.freeTransform", json!({"tx": 3, "target": "sky"})),
        ("edit.freeTransform", json!({"tx": 3, "target": "layers", "layers": [777]})),
        ("edit.freeTransform", json!({"matrix": [1, 1, 0, 1, 1, 0, 0, 0, 1]})),
        ("edit.transform.rotate", json!({"angle": 5, "reference": "nose"})),
    ];
    for (id, p) in cases {
        let mut s = full();
        let before = s.doc.clone_doc();
        assert!(s.dispatch(id, &p).is_err(), "{id} {p} gives no error");
        assert!(s.past.is_empty() && !s.dirty, "{id} {p}");
        assert_eq!((s.doc.w, s.doc.h, s.doc.ppi, s.doc.layers.len()), (before.w, before.h, before.ppi, before.layers.len()));
        assert!(before.layers.iter().zip(&s.doc.layers).all(|(a, b)| a.pixels.data == b.pixels.data && a.offset_x == b.offset_x));
    }
    let lock = |f: fn(&mut Layer)| {
        let mut s = full();
        s.doc.has_selection = false;
        f(&mut s.doc.layers[1]);
        s
    };
    assert!(lock(|l| l.flags.locked_all = true).dispatch("edit.freeTransform", &json!({"tx": 1})).unwrap_err().contains("Bild ü"));
    assert!(lock(|l| l.flags.locked_position = true).dispatch("edit.freeTransform", &json!({"tx": 1})).is_err());
    let mut s = lock(|l| l.flags.locked_pixels = true);
    assert!(s.dispatch("edit.transform.rotate", &json!({"angle": 5})).is_err());
    assert!(s.dispatch("edit.freeTransform", &json!({"tx": 1})).is_ok());
}

#[test]
fn very_small_and_very_long_documents_work() {
    let mut s = StudioSession::new_blank("1", 1, 1, RED);
    run(&mut s, "image.imageSize", json!({"width": 16384, "height": 1}));
    assert_eq!((s.doc.w, s.composite_output().get_pixel(9000, 0)), (16384, RED));
    run(&mut s, "image.imageRotation.90CW", json!({}));
    run(&mut s, "image.imageSize", json!({"width": 1, "height": 1}));
    run(&mut s, "image.imageRotation.arbitrary", json!({"angle": 45}));
    assert!(s.doc.w <= 2 && s.doc.h <= 2);
    // A gradient turns with the document.
    let mut g = StudioSession::new_blank("g", 40, 40, Rgba8::white());
    let fill = FillSpec::LinearGradient { start: Rgba8::black(), end: Rgba8::white(), angle_deg: 0 };
    let i = g.doc.add_layer(Layer::new_fill(0, b"fill", fill));
    let turned = g.composite_output().rotate_90_cw();
    run(&mut g, "image.imageRotation.90CW", json!({}));
    assert!(matches!(g.doc.layers[i].fill, FillSpec::LinearGradient { angle_deg: 90, .. }));
    let out = g.composite_output();
    assert!(out.data.iter().zip(&turned.data).all(|(a, b)| a.abs_diff(*b) <= 8));
}

#[test]
fn photos_on_a_scan_are_found_and_straightened() {
    let mut s = StudioSession::new_blank("scan", 700, 500, Rgba8::new(246, 245, 243, 255));
    let photo = |w: u32, h: u32, c: Rgba8| {
        let mut p = Surface::new(w, h, c);
        (0..w).for_each(|x| (0..h / 4).for_each(|y| p.set_pixel(x, y, Rgba8::new(20, 60, 20, 255))));
        p
    };
    let list = [(180, 120, 7.0, 150.0, 120.0), (160, 200, -11.0, 480.0, 160.0), (200, 130, 0.0, 200.0, 380.0)];
    for (w, h, deg, cx, cy) in list {
        let m = Mat3::translate(-(w as f64) / 2.0, -(h as f64) / 2.0).then(&Mat3::rotate_deg(deg)).then(&Mat3::translate(cx, cy));
        let p = warp::transform_surface(&photo(w, h, RED), &m, &warp::Window::canvas(700, 500), &Options::default()).unwrap();
        for y in 0..p.image.h {
            for x in 0..p.image.w {
                s.doc.layers[0].pixels.blend_pixel_over(x + p.x as u32, y + p.y as u32, p.image.get_pixel(x, y), 255);
            }
        }
    }
    // Dust.
    (0..60).for_each(|i| s.doc.layers[0].pixels.set_pixel(600 + i % 2, 400 + i, Rgba8::black()));
    let found = scan::find_photos(&s.doc.layers[0].pixels, &scan::Search { tolerance: 24, min_part: 0.02 });
    assert_eq!(found.len(), 3, "{found:?}");
    for (p, (w, h, deg, cx, cy)) in found.iter().zip(list) {
        assert!((p.angle - deg).abs() < 0.4, "{p:?} and {deg}");
        assert!((p.w - w as f64).abs() < 3.0 && (p.h - h as f64).abs() < 3.0, "{p:?}");
        assert!((p.center.0 - cx).abs() < 1.5 && (p.center.1 - cy).abs() < 1.5, "{p:?}");
    }
    assert_eq!(scan::split_documents(&s, &scan::Search { tolerance: 24, min_part: 0.02 }, 1, &Options::default()).unwrap().len(), 3);
    let v = run(&mut s, "image.autoCropStraighten", json!({"inset": 2}));
    assert_eq!((v["count"].as_u64(), s.doc.layers.len()), (Some(3), 4));
    let l = &s.doc.layers[1].pixels;
    // The background does not appear in the photo.
    assert!(l.data.chunks(4).all(|p| p[3] == 255 && p[2] < 120), "the photo has a border");
    assert!(StudioSession::new_blank("e", 90, 90, Rgba8::white()).dispatch("image.autoCropStraighten", &json!({})).is_err());
}

#[test]
fn overlays_stay_in_the_crop_box() {
    let b = (10.0, 20.0, 110.0, 80.0);
    for name in crop::OVERLAY_NAMES {
        for orientation in 0..4 {
            let lines = crop::overlay_lines(crop::Overlay::parse(name).unwrap(), b, orientation);
            assert!(!lines.is_empty(), "{name}");
            for p in lines.iter().flatten() {
                assert!(p.0 > b.0 - 1e-6 && p.0 < b.2 + 1e-6 && p.1 > b.1 - 1e-6 && p.1 < b.3 + 1e-6, "{name}: {p:?}");
            }
        }
    }
    let thirds = crop::overlay_lines(crop::Overlay::Thirds, b, 0);
    assert!((thirds[0][0].0 - 43.333).abs() < 0.001 && thirds.len() == 4);
    // The short lines of the triangle are at a right angle to the diagonal.
    let t = crop::overlay_lines(crop::Overlay::Triangle, b, 0);
    let d = |l: &[(f64, f64)]| (l[1].0 - l[0].0, l[1].1 - l[0].1);
    let (a, c) = (d(&t[0]), d(&t[1]));
    assert!((a.0 * c.0 + a.1 * c.1).abs() < 1e-9);
    let areas = crop::Shield::areas((200.0, 100.0), b);
    let sum: f64 = areas.iter().map(|r| (r.2 - r.0) * (r.3 - r.1)).sum();
    assert_eq!(sum, 200.0 * 100.0 - 100.0 * 60.0);
}

#[test]
fn the_state_survives_the_project_file_and_damaged_data_gives_errors() {
    let mut s = State { exact_ppi: Some(299.99), ..State::default() };
    s.unlinked_masks.insert(7);
    s.layer_matrices.insert(3, OwnMatrix { matrix: Mat3::rotate_deg(12.5), x: -4, y: 9, w: 30, h: 20 });
    let chunks = s.save_chunks();
    let mut t = State::default();
    t.load_chunks(&chunks).unwrap();
    assert_eq!((t.exact_ppi, &t.unlinked_masks, &t.layer_matrices), (Some(299.99), &s.unlinked_masks, &s.layer_matrices));
    assert!(State::default().save_chunks().is_empty());
    let data = &chunks[0].data;
    for n in 0..data.len() {
        assert!(State::default().load_chunks(&[Chunk::new("geometry.json", data[..n].to_vec())]).is_err(), "{n}");
    }
    for i in 0..data.len() {
        let mut d = data.clone();
        d[i] ^= 0x15;
        // A changed byte gives an error or valid data, but no panic.
        let _ = State::default().load_chunks(&[Chunk::new("geometry.json", d)]);
    }
    assert!(State::default().load_chunks(&[Chunk::new("other", vec![1, 2])]).is_ok());
}

#[test]
fn the_resolution_has_a_valid_value_for_damaged_files() {
    let mut s = StudioSession::new_blank("r", 10, 10, RED);
    assert_eq!(resolution(&s), 72.0);
    for bad in [0, u32::MAX] {
        s.doc.ppi = bad;
        assert_eq!(resolution(&s), 72.0);
    }
    set_resolution(&mut s, 118.11).unwrap();
    assert_eq!((s.doc.ppi, resolution(&s)), (118, 118.11));
    // Another part of the program changes the rounded value.
    s.doc.ppi = 300;
    assert_eq!(resolution(&s), 300.0);
    assert!(set_resolution(&mut s, f64::NAN).is_err());
}

#[test]
fn the_preview_agrees_with_the_result() {
    let mut s = full();
    s.doc.has_selection = false;
    s.doc.layers[1].has_mask = false;
    let r = Request { layers: vec![s.doc.layers[1].id], ..Request::default() };
    let m = Mat3::rotate_deg(25.0).about(30.0, 15.0);
    let (p, scale) = free::preview(&s, &m, &r, 100).unwrap();
    assert_eq!((p.w, p.h, scale), (100, 60, Mat3::IDENTITY));
    free::apply(&mut s, "Rotate", &m, &r).unwrap();
    let l = &s.doc.layers[1];
    let sum: u32 = l.pixels.data.chunks(4).map(|p| p[3] as u32).sum();
    let fast: u32 = p.data.chunks(4).map(|p| p[3] as u32).sum();
    assert!(sum.abs_diff(fast) < sum / 50, "{sum} and {fast}");
    assert_eq!(free::preview(&s, &m, &r, 50).unwrap().0.w, 50);
}

#[test]
fn the_preview_of_a_smart_object_uses_its_source() {
    let mut s = StudioSession::new_blank("o", 100, 100, Rgba8::white());
    let mut l = Layer::new_raster(0, b"smart", 40, 20, RED);
    l.kind = LayerKind::SmartObject;
    (l.offset_x, l.offset_y) = (30, 40);
    let i = s.doc.add_layer(l);
    s.smart_objects.insert(s.doc.layers[i].id, SmartObjectData::from_surface(Surface::new(40, 20, RED)));
    let r = Request { layers: vec![s.doc.layers[i].id], ..Request::default() };
    // The small layer has only 10 x 5 pixels. The source still has all of them.
    free::apply(&mut s, "Scale", &Mat3::scale(0.25, 0.25).about(50.0, 50.0), &r).unwrap();
    let m = Mat3::scale(4.0, 4.0).about(50.0, 50.0);
    let (p, _) = free::preview(&s, &m, &r, 100).unwrap();
    free::apply(&mut s, "Scale", &m, &r).unwrap();
    let l = &s.doc.layers[i];
    let mut difference = 0;
    for (x, y) in (0..100).flat_map(|y| (0..100).map(move |x| (x, y))) {
        let (lx, ly) = (x - l.offset_x, y - l.offset_y);
        let inside = lx >= 0 && ly >= 0 && lx < l.pixels.w as i32 && ly < l.pixels.h as i32;
        let a = if inside { l.pixels.get_pixel(lx as u32, ly as u32).a } else { 0 };
        difference += a.abs_diff(p.get_pixel(x as u32, y as u32).a) as u32;
    }
    assert!(difference < 40 * 20 * 255 / 10, "{difference}");
}

#[test]
fn lists_of_layers_and_linked_layers_have_one_box_and_one_undo_step() {
    let mut s = StudioSession::new_blank("l", 100, 60, Rgba8::white());
    let ids = [(10, 10), (40, 20), (70, 30)].map(|at| {
        let mut l = Layer::new_raster(0, b"box", 10, 10, RED);
        (l.offset_x, l.offset_y) = at;
        let i = s.doc.add_layer(l);
        s.doc.layers[i].id
    });
    let at = |s: &StudioSession| [1, 2, 3].map(|i| (s.doc.layers[i].offset_x, s.doc.layers[i].offset_y));
    run(&mut s, "edit.transform.rotate180", json!({"layerIds": [ids[0], ids[1]]}));
    assert_eq!(at(&s), [(40, 20), (10, 10), (70, 30)]);
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(at(&s), [(10, 10), (40, 20), (70, 30)]);
    // The first layer is linked with the third layer.
    s.v5.compositor.links = vec![vec![ids[0], ids[2]]];
    s.v5.compositor.selected.clear();
    s.doc.active_layer = 1;
    run(&mut s, "edit.freeTransform", json!({"tx": 5}));
    assert_eq!(at(&s), [(15, 10), (40, 20), (75, 30)]);
    s.v5.compositor.selected = vec![ids[0], ids[1]];
    run(&mut s, "edit.freeTransform", json!({"ty": 2}));
    assert_eq!(at(&s), [(15, 12), (40, 22), (75, 32)]);
    // One layer alone aligns with its linked layers. A list aligns only its layers.
    s.v5.compositor.selected.clear();
    run(&mut s, "layer.align.leftEdges", json!({}));
    assert_eq!(at(&s), [(15, 12), (40, 22), (15, 32)]);
    run(&mut s, "layer.align.rightEdges", json!({"layerIds": [ids[0], ids[1]]}));
    assert_eq!(at(&s), [(40, 12), (40, 22), (15, 32)]);
    assert!(s.dispatch("edit.freeTransform", &json!({"tx": 1, "layerIds": [999]})).unwrap_err().contains("999"));
    assert!(s.dispatch("layer.align.leftEdges", &json!({"layerIds": [999]})).unwrap_err().contains("999"));
}

#[test]
fn a_channel_protects_pixels_in_a_content_aware_scale() {
    let mut s = StudioSession::new_blank("c", 60, 20, Rgba8::white());
    let mut mask = Mask8::new(60, 20, 0);
    for (x, y) in (0..20).flat_map(|y| (0..60).map(move |x| (x, y))) {
        let flat = (20..40).contains(&x);
        let v = if x % 2 == 0 { 0 } else { 255 };
        s.doc.layers[0].pixels.set_pixel(x, y, if flat { RED } else { Rgba8 { r: v, g: v, b: v, a: 255 } });
        mask.set(x, y, if flat { 255 } else { 0 });
    }
    s.alpha_channels.push(AlphaChannel { name: "keep".into(), mask, visible: true, tint: RED });
    let red = |s: &StudioSession| {
        let l = &s.doc.layers[0].pixels;
        (0..l.w).map(|x| l.get_pixel(x, 10)).filter(|c| c.r > 200 && c.g < 60).count()
    };
    let v = run(&mut s, "edit.contentAwareScale", json!({"widthPct": 75, "protectChannel": "keep"}));
    assert_eq!((&v["width"], &v["protected"], red(&s)), (&json!(45), &json!(true), 20));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc.layers[0].pixels.w, 60);
    run(&mut s, "edit.contentAwareScale", json!({"widthPct": 75}));
    assert!(red(&s) < 20);
    let e = s.dispatch("edit.contentAwareScale", &json!({"protectChannel": "none"})).unwrap_err();
    assert!(e.contains("protectChannel"), "{e}");
}

#[test]
fn a_content_aware_scale_keeps_the_values_of_a_16_bit_layer() {
    use crate::studio5::deep;
    let mut s = StudioSession::new_blank("c", 60, 20, Rgba8::white());
    (s.bit_depth, s.doc.depth) = (BitDepth::U16, BitDepth::U16);
    // 1200 different values in the red channel. An 8-bit image can store only 256 of them.
    let rgba: Vec<f32> = (0..1200).flat_map(|i| [(i as f32 * 50.0 + 100.0) / 65535.0, 0.5, 0.25, 1.0]).collect();
    deep::store(&mut s, 1, DeepBuffer { w: 60, h: 20, rgba: std::sync::Arc::new(rgba) }).unwrap();
    run(&mut s, "edit.contentAwareScale", json!({"width": 45}));
    let d = deep::resolve(&s, 1).unwrap();
    assert_eq!((d.w, d.h, s.doc.layers[0].pixels.w), (45, 20, 45));
    let mut red: Vec<u32> = d.rgba.iter().step_by(4).map(|v| (v * 65535.0).round() as u32).collect();
    red.sort_unstable();
    red.dedup();
    assert_eq!(red.len(), 900);
}

/// Release timings: `cargo test --release --lib studio5::transform -- --ignored --nocapture`.
#[test]
#[ignore]
fn timing() {
    let photo = |w: u32, h: u32| {
        let mut s = Surface::new(w, h, Rgba8::white());
        s.data.chunks_exact_mut(4).enumerate().for_each(|(i, p)| {
            let n = (i as u32).wrapping_mul(2_654_435_761) >> 24;
            (p[0], p[1], p[2]) = (n as u8, (i % 251) as u8, (i / w as usize % 255) as u8);
        });
        s
    };
    let time = |name: &str, f: &mut dyn FnMut()| {
        let best = (0..3)
            .map(|_| {
                let t = std::time::Instant::now();
                f();
                t.elapsed().as_secs_f64() * 1000.0
            })
            .fold(f64::MAX, f64::min);
        println!("{name}: {best:.0} ms");
    };
    let (large, small) = (photo(6000, 4000), photo(1920, 1080));
    for m in Method::ALL {
        let o = Options::new(m);
        time(&format!("6000x4000 to 1920x1080, {}", m.name()), &mut || drop(resample::resize_surface(&large, 1920, 1080, &o).unwrap()));
        time(&format!("1920x1080 to 6000x4000, {}", m.name()), &mut || drop(resample::resize_surface(&small, 6000, 4000, &o).unwrap()));
    }
    let w = warp::Window::around(1920, 1080);
    let turn = Mat3::rotate_deg(15.0).about(960.0, 540.0);
    time("turn 1920x1080 by 15 degrees, bicubic", &mut || drop(warp::transform_surface(&small, &turn, &w, &Options::new(Method::Bicubic)).unwrap()));
    time("turn 1920x1080 by 90 degrees", &mut || drop(warp::transform_surface(&small, &Mat3::rotate_deg(90.0), &w, &Options::default()).unwrap()));
    let mut s = StudioSession::new_blank("t", 1920, 1080, Rgba8::white());
    s.doc.layers[0].pixels = small.clone();
    let r = Request::default();
    time("free transform preview at 960 pixels", &mut || drop(free::preview(&s, &turn, &r, 960).unwrap()));
}

/// A second session with the same document.
trait CloneForTest {
    fn clone_for_test(&self) -> StudioSession;
}

impl CloneForTest for StudioSession {
    fn clone_for_test(&self) -> StudioSession {
        let mut s = StudioSession::new_blank("copy", 1, 1, Rgba8::white());
        s.doc = self.doc.clone_doc();
        s.v5 = self.v5.clone();
        s
    }
}

#[test]
fn the_data_of_other_areas_changes_one_time() {
    use crate::studio5::layout::canvas::CanvasMap;
    let steps = |m: &Mat3| connect::canvas_steps(m).unwrap();
    let at = |m: &Mat3, x: f64, y: f64| steps(m).into_iter().fold((x, y), |p, s: CanvasMap| s.point(p.0, p.1));
    let turn = turn_matrix(200, 100, 90.0, true).0;
    let crop = Mat3::scale(-2.0, 3.0).then(&Mat3::translate(7.0, -4.0));
    for m in [turn, turn_matrix(200, 100, -90.0, true).0, turn_matrix(200, 100, 180.0, true).0, crop, Mat3::translate(5.0, 0.0)] {
        for (x, y) in [(0.0, 0.0), (30.0, 10.0), (200.0, 100.0)] {
            let (a, b) = (at(&m, x, y), m.apply(x, y));
            assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{a:?} {b:?}");
        }
    }
    assert!(connect::canvas_steps(&Mat3::rotate_deg(30.0)).is_none());

    let mut s = full();
    run(&mut s, "image.imageSize", json!({"width": 200, "height": 120}));
    let node = &s.v5.vector.paths[0].path.subpaths[0].anchors[0];
    assert_eq!((node.p.x, node.p.y), (40.0, 20.0));
    assert_eq!((s.paths[0].nodes[0].x, s.paths[0].nodes[0].y), (40.0, 20.0));
    assert_eq!(s.doc.guides.iter().map(|g| (g.horizontal, g.pos_px)).collect::<Vec<_>>(), [(true, 20), (false, 40)]);
    assert_eq!(s.v5.layout.content.guides.iter().map(|g| g.pos).collect::<Vec<_>>(), [20.0, 40.0]);
}

#[test]
fn an_empty_part_of_a_layer_gives_an_error() {
    let mut s = StudioSession::new_blank("t", 40, 30, Rgba8::transparent());
    s.doc.layers[0].pixels.set_pixel(3, 3, Rgba8::new(9, 9, 9, 255));
    run(&mut s, "select.rect", json!({"x": 10, "y": 10, "w": 9, "h": 9}));
    let steps = s.past.len();
    let r = s.dispatch("edit.freeTransform", &json!({"tx": 5, "target": "selectedPixels"}));
    assert!(r.unwrap_err().contains("no pixels"));
    assert_eq!(s.past.len(), steps);
}

#[test]
fn a_perspective_matrix_works_when_the_corner_of_the_document_is_behind_the_horizon() {
    let make = || {
        let mut s = StudioSession::new_blank("t", 200, 160, Rgba8::transparent());
        for (x, y) in (40..60).flat_map(|y| (30..70).map(move |x| (x, y))) {
            s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(255, (x * 3) as u8, 0, 255));
        }
        s
    };
    // This matrix moves the corner (30, 40) to (20, 25). The other three corners stay. Its last number is negative.
    let matrix = [2.5625, 0.875, -91.875, 1.125, 2.5, -108.75, 0.01875, 0.0125, -0.0625];
    let (mut a, mut b, mut c) = (make(), make(), make());
    let corners = json!([[20, 25], [70, 40], [70, 60], [30, 60]]);
    run(&mut a, "edit.freeTransform", json!({"matrix": matrix, "target": "layers"}));
    run(&mut b, "edit.freeTransform", json!({"corners": corners, "target": "layers"}));
    // The size of the numbers has no meaning.
    run(&mut c, "edit.freeTransform", json!({"matrix": matrix.map(|v| v * -8.0), "target": "layers"}));
    let pictures = [&a, &b, &c].map(|s| s.composite_output());
    for p in &pictures[1..] {
        let far = p.data.iter().zip(&pictures[0].data).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(far <= 1, "{far}");
    }
    assert!(pictures[0].get_pixel(24, 28).a > 0 && pictures[0].get_pixel(68, 58).a > 0);
}
