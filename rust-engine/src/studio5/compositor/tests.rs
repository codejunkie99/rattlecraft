//! Tests of the renderer and the commands with values that are calculated by hand or with a
//! slow reference that does not share code with the renderer.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::options::{BlendOptions, GlobalLight, Knockout, MaskOptions};
use super::style::*;
use super::*;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::raster::Mask8;
use crate::studio5::blend::BLEND_MODES;

fn session(w: u32, h: u32, bg: Rgba8) -> StudioSession {
    StudioSession::new_blank("t", w, h, bg)
}

fn gray(v: u8) -> Rgba8 {
    Rgba8::new(v, v, v, 255)
}

/// Adds a layer with a filled rectangle and returns its id.
fn add(s: &mut StudioSession, x: u32, y: u32, w: u32, h: u32, c: Rgba8) -> u32 {
    let mut l = Layer::new_raster(0, b"L", s.doc.w, s.doc.h, Rgba8::transparent());
    for py in y..y + h {
        for px in x..x + w {
            l.pixels.set_pixel(px, py, c);
        }
    }
    let i = s.doc.add_layer(l);
    s.doc.layers[i].id
}

fn layer(s: &mut StudioSession, id: u32) -> &mut Layer {
    let i = s.doc.find_layer_index(id).unwrap();
    &mut s.doc.layers[i]
}

fn at(s: &StudioSession, x: u32, y: u32) -> [u8; 4] {
    let p = composite_output(s).get_pixel(x, y);
    [p.r, p.g, p.b, p.a]
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= 1)
}

// ---------------------------------------------------------------------------------------
// The slow reference for the blend modes, from the W3C and ISO 32000 formulas.

fn slow_channel(m: BlendMode, b: f64, s: f64) -> Option<f64> {
    use BlendMode as M;
    let burn = |b: f64, s: f64| {
        if b >= 1.0 {
            1.0
        } else if s <= 0.0 {
            0.0
        } else {
            1.0 - ((1.0 - b) / s).min(1.0)
        }
    };
    let dodge = |b: f64, s: f64| {
        if b <= 0.0 {
            0.0
        } else if s >= 1.0 {
            1.0
        } else {
            (b / (1.0 - s)).min(1.0)
        }
    };
    let hard = |b: f64, s: f64| if s <= 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) };
    Some(match m {
        M::Normal | M::Dissolve | M::PassThrough => s,
        M::Darken => b.min(s),
        M::Multiply => b * s,
        M::ColorBurn => burn(b, s),
        M::LinearBurn => (b + s - 1.0).max(0.0),
        M::Lighten => b.max(s),
        M::Screen => 1.0 - (1.0 - b) * (1.0 - s),
        M::ColorDodge => dodge(b, s),
        M::LinearDodge => (b + s).min(1.0),
        M::Overlay => hard(s, b),
        M::SoftLight => {
            let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
            if s <= 0.5 { b - (1.0 - 2.0 * s) * b * (1.0 - b) } else { b + (2.0 * s - 1.0) * (d - b) }
        }
        M::HardLight => hard(b, s),
        M::VividLight => {
            if s <= 0.5 {
                burn(b, 2.0 * s)
            } else {
                dodge(b, 2.0 * s - 1.0)
            }
        }
        M::LinearLight => (b + 2.0 * s - 1.0).clamp(0.0, 1.0),
        M::PinLight => {
            if s <= 0.5 {
                b.min(2.0 * s)
            } else {
                b.max(2.0 * s - 1.0)
            }
        }
        M::HardMix => {
            if b + s >= 1.0 - 1e-6 {
                1.0
            } else {
                0.0
            }
        }
        M::Difference => (b - s).abs(),
        M::Exclusion => b + s - 2.0 * b * s,
        M::Subtract => (b - s).max(0.0),
        M::Divide => {
            if s <= 0.0 {
                if b <= 0.0 { 0.0 } else { 1.0 }
            } else {
                (b / s).min(1.0)
            }
        }
        _ => return None,
    })
}

fn slow_color(m: BlendMode, b: [f64; 3], s: [f64; 3]) -> Option<[f64; 3]> {
    use BlendMode as M;
    let lum = |c: [f64; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let low = |c: [f64; 3]| c[0].min(c[1]).min(c[2]);
    let high = |c: [f64; 3]| c[0].max(c[1]).max(c[2]);
    let set_lum = |c: [f64; 3], l: f64| {
        let d = l - lum(c);
        let mut c = c.map(|v| v + d);
        let (l, n, x) = (lum(c), low(c), high(c));
        if n < 0.0 {
            c = c.map(|v| l + (v - l) * l / (l - n));
        }
        if x > 1.0 {
            c = c.map(|v| l + (v - l) * (1.0 - l) / (x - l));
        }
        c
    };
    let set_sat = |c: [f64; 3], s: f64| {
        let (n, x) = (low(c), high(c));
        if x > n { c.map(|v| (v - n) * s / (x - n)) } else { [0.0; 3] }
    };
    let sat = |c: [f64; 3]| high(c) - low(c);
    Some(match m {
        M::Hue => set_lum(set_sat(s, sat(b)), lum(b)),
        M::Saturation => set_lum(set_sat(b, sat(s)), lum(b)),
        M::Color => set_lum(s, lum(b)),
        M::Luminosity => set_lum(b, lum(s)),
        M::DarkerColor => {
            if lum(s) < lum(b) {
                s
            } else {
                b
            }
        }
        M::LighterColor => {
            if lum(s) > lum(b) {
                s
            } else {
                b
            }
        }
        _ => {
            let c: Vec<f64> = (0..3).filter_map(|i| slow_channel(m, b[i], s[i])).collect();
            <[f64; 3]>::try_from(c).ok()?
        }
    })
}

#[test]
fn each_blend_mode_matches_the_slow_reference() {
    let steps = [0.0, 0.1, 0.25, 0.4, 0.5, 0.62, 0.8, 1.0];
    let mut checked = 0;
    for (mode, name, _) in BLEND_MODES {
        for (i, b0) in steps.iter().enumerate() {
            for (j, s0) in steps.iter().enumerate() {
                let b = [*b0, steps[(i + 3) % 8], steps[(i + 5) % 8]];
                let s = [*s0, steps[(j + 2) % 8], steps[(j + 7) % 8]];
                let Some(want) = slow_color(*mode, b, s) else { continue };
                let got = math::blend_color(*mode, b.map(|v| v as f32), s.map(|v| v as f32), false);
                for k in 0..3 {
                    assert!((got[k] as f64 - want[k]).abs() < 2e-5, "{name} b {b:?} s {s:?}: {got:?} and {want:?}");
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 64 * 28, "27 modes and Pass Through");
}

fn one(m: math::Mix, b: f32, ba: f32, s: f32, a: f32) -> (f32, f32) {
    let (mut r, mut g, mut bl, mut al) = ([b * ba], [0.0], [0.0], [ba]);
    let d = math::Dst { r: &mut r, g: &mut g, b: &mut bl, a: &mut al };
    math::blend(m, d, math::Src { r: &[s], g: &[0.0], b: &[0.0] }, &[a]);
    (r[0], al[0])
}

#[test]
fn fill_differs_from_opacity_only_for_the_eight_special_modes() {
    let run = |mode, fill, a| one(math::Mix { mode, fill, atop: false, hdr: false }, 0.6, 1.0, 0.4, a).0;
    for (mode, want) in [
        (BlendMode::LinearBurn, 0.3),
        (BlendMode::LinearDodge, 0.8),
        (BlendMode::Difference, 0.4),
        (BlendMode::ColorBurn, 1.0 - 0.4 / 0.7),
        (BlendMode::ColorDodge, 0.6 / 0.8),
        (BlendMode::LinearLight, 0.5),
        (BlendMode::HardMix, 0.6),
    ] {
        assert!((run(mode, 0.5, 1.0) - want).abs() < 1e-5, "{mode:?}: {}", run(mode, 0.5, 1.0));
    }
    // For the other modes, fill is equal to opacity: 0.6 to 0.24 at 50 %.
    assert!((run(BlendMode::Multiply, 0.5, 1.0) - 0.42).abs() < 1e-6);
    assert!((run(BlendMode::Multiply, 1.0, 0.5) - 0.42).abs() < 1e-6);
}

#[test]
fn the_opacity_of_an_effect_is_inside_the_formula_of_the_special_modes() {
    let run = |mode, b: f32, ab: f32, s: f32, a: f32| {
        let (mut r, mut g, mut bl, mut al) = ([b * ab], [b * ab], [b * ab], [ab]);
        let d = math::Dst { r: &mut r, g: &mut g, b: &mut bl, a: &mut al };
        math::blend_effect(math::Mix::new(mode, false), d, math::Src { r: &[s], g: &[s], b: &[s] }, &[a]);
        (r[0], al[0])
    };
    for (mode, want) in [
        (BlendMode::LinearDodge, 1.0),
        (BlendMode::LinearBurn, 0.5),
        (BlendMode::Difference, 0.2),
        (BlendMode::ColorDodge, 1.0),
        (BlendMode::ColorBurn, 1.0 - 0.4 / 0.9),
        (BlendMode::LinearLight, 0.9),
        // The other modes mix the result, as before.
        (BlendMode::Screen, 0.6 + 0.5 * (0.92 - 0.6)),
        (BlendMode::Normal, 0.7),
    ] {
        let (c, a) = run(mode, 0.6, 1.0, 0.8, 0.5);
        assert!((c - want).abs() < 1e-5 && a == 1.0, "{mode:?}: {c} instead of {want}");
        // Without a backdrop, each mode shows the source.
        let (c, a) = run(mode, 0.0, 0.0, 0.8, 0.5);
        assert!((c - 0.4).abs() < 1e-6 && (a - 0.5).abs() < 1e-6, "{mode:?}: {c} {a}");
        // Half of a pixel has a backdrop.
        let (c, a) = run(mode, 0.6, 0.5, 0.8, 0.5);
        assert!((c - (want * 0.5 + 0.8 * 0.25)).abs() < 1e-5 && (a - 0.75).abs() < 1e-6, "{mode:?}: {c} {a}");
    }
}

#[test]
fn a_gradient_overlay_of_a_shape_uses_the_box_of_the_shape() {
    let mut s = session(100, 60, Rgba8::white());
    let mut l = Layer::new_raster(0, b"fill", 1, 1, Rgba8::transparent());
    l.kind = LayerKind::Fill;
    l.has_mask = true;
    l.mask = Mask8::new(100, 60, 0);
    (20..40).for_each(|y| (30..50).for_each(|x| l.mask.set(x, y, 255)));
    let i = s.doc.add_layer(l);
    let id = s.doc.layers[i].id;
    let stops = json!([[0, "#000000", 1], [1, "#ffffff", 1]]);
    style(&mut s, "gradientOverlay", json!({"layer": id, "stops": stops, "angle": 0, "scale": 100, "blend": "normal", "opacity": 100}));
    let (a, b) = (at(&s, 31, 30)[0], at(&s, 48, 30)[0]);
    assert!(a < 30 && b > 225, "{a} {b}");
}

#[test]
fn alpha_follows_the_compositing_formula() {
    // Multiply over a half transparent backdrop: 0.5·0.5·(0.6·0.4) + 0.5·0.5·0.6 + 0.5·0.5·0.4.
    let (c, a) = one(math::Mix::new(BlendMode::Multiply, false), 0.6, 0.5, 0.4, 0.5);
    assert!((c - (0.06 + 0.15 + 0.1)).abs() < 1e-6 && (a - 0.75).abs() < 1e-6, "{c} {a}");
    // An adjustment keeps the alpha of the backdrop.
    let (c, a) = one(math::Mix { atop: true, ..math::Mix::new(BlendMode::Normal, false) }, 0.6, 0.5, 0.4, 1.0);
    assert!((c - 0.2).abs() < 1e-6 && a == 0.5);
}

// ---------------------------------------------------------------------------------------
// Groups, clipping, masks and blending options.

fn group(s: &mut StudioSession, ids: &[u32]) -> u32 {
    let r = s.dispatch("layer.groupLayers", &json!({"layers": ids})).unwrap();
    r["group"].as_u64().unwrap() as u32
}

#[test]
fn group_opacity_applies_to_the_complete_group() {
    let mut s = session(8, 8, gray(0));
    let a = add(&mut s, 0, 0, 8, 8, gray(255));
    let b = add(&mut s, 0, 0, 8, 8, gray(255));
    let g = group(&mut s, &[a, b]);
    layer(&mut s, g).opacity = 128;
    // Two white layers at 50 % would give 75 %. The group gives 50 %.
    assert!(near(at(&s, 3, 3), [128, 128, 128, 255]));
    layer(&mut s, g).blend = BlendMode::Normal;
    assert!(near(at(&s, 3, 3), [128, 128, 128, 255]));
    layer(&mut s, g).flags.visible = false;
    assert_eq!(at(&s, 3, 3), [0, 0, 0, 255]);
}

#[test]
fn an_isolated_group_hides_the_backdrop_from_its_layers() {
    let mut s = session(8, 8, gray(128));
    let a = add(&mut s, 0, 0, 8, 8, gray(128));
    layer(&mut s, a).blend = BlendMode::Multiply;
    let g = group(&mut s, &[a]);
    assert!(near(at(&s, 1, 1), [64, 64, 64, 255]), "Pass Through: multiply with the backdrop");
    layer(&mut s, g).blend = BlendMode::Normal;
    assert!(near(at(&s, 1, 1), [128, 128, 128, 255]), "isolated: nothing to multiply");
}

#[test]
fn clipped_layers_stay_inside_their_base() {
    let mut s = session(16, 16, gray(0));
    let base = add(&mut s, 4, 4, 4, 4, Rgba8::new(255, 0, 0, 128));
    let top = add(&mut s, 0, 0, 16, 16, Rgba8::new(0, 255, 0, 255));
    layer(&mut s, top).flags.clipped = true;
    assert_eq!(at(&s, 0, 0), [0, 0, 0, 255]);
    assert!(near(at(&s, 5, 5), [0, 128, 0, 255]));
    layer(&mut s, base).flags.visible = false;
    assert_eq!(at(&s, 5, 5), [0, 0, 0, 255], "a hidden base hides its clipped layers");
}

#[test]
fn masks_use_density_and_vector_masks_multiply() {
    let mut s = session(8, 8, gray(0));
    let a = add(&mut s, 0, 0, 8, 8, gray(255));
    layer(&mut s, a).mask = Mask8::new(8, 8, 0);
    layer(&mut s, a).has_mask = true;
    assert_eq!(at(&s, 2, 2)[0], 0);
    s.v5.compositor.masks.insert(a, MaskOptions { density: 0.6, ..MaskOptions::default() });
    assert!(near(at(&s, 2, 2), [102, 102, 102, 255]), "a black mask at 60 % density hides 60 %");
    layer(&mut s, a).has_mask = false;
    s.vector_masks.insert(a, Mask8::new(8, 8, 51));
    assert!(near(at(&s, 2, 2), [51, 51, 51, 255]));
}

#[test]
fn blend_if_splits_the_range() {
    let mut s = session(4, 1, gray(0));
    let a = add(&mut s, 0, 0, 4, 1, gray(200));
    for (x, v) in [(0, 40), (1, 100), (2, 150), (3, 220)] {
        s.doc.layers[0].pixels.set_pixel(x, 0, gray(v));
    }
    let mut st = LayerStyle { enabled: true, ..LayerStyle::default() };
    // The layer shows fully from 200 and starts at 100.
    st.blend_if[0].underlying = [100, 200, 255, 255];
    s.v5.compositor.styles.insert(a, st);
    assert_eq!(at(&s, 0, 0)[0], 40);
    assert_eq!(at(&s, 1, 0)[0], 100);
    assert!(near(at(&s, 2, 0), [175, 175, 175, 255]), "half of the way from 150 to 200");
    assert_eq!(at(&s, 3, 0)[0], 200);
}

#[test]
fn channels_and_knockouts() {
    let mut s = session(8, 8, Rgba8::new(10, 20, 30, 255));
    let mid = add(&mut s, 0, 0, 8, 8, Rgba8::new(200, 200, 200, 255));
    let top = add(&mut s, 0, 0, 4, 8, Rgba8::new(255, 255, 255, 255));
    let mut o = BlendOptions { channels: [true, false, true], ..BlendOptions::default() };
    s.v5.compositor.options.insert(top, o.clone());
    assert_eq!(at(&s, 1, 1), [255, 200, 255, 255]);
    o = BlendOptions { knockout: Knockout::Deep, ..BlendOptions::default() };
    s.v5.compositor.options.insert(top, o);
    layer(&mut s, top).fill_opacity = 0;
    assert_eq!(at(&s, 1, 1), [10, 20, 30, 255], "a deep knockout shows the Background layer");
    assert_eq!(at(&s, 6, 1), [200, 200, 200, 255]);
    let g = group(&mut s, &[mid, top]);
    assert_eq!(at(&s, 1, 1), [10, 20, 30, 255]);
    assert_eq!(layer(&mut s, g).kind, LayerKind::Group);
}

#[test]
fn adjustments_act_on_the_layers_below_and_on_the_clipping_base() {
    let mut s = session(8, 8, gray(50));
    let base = add(&mut s, 0, 0, 4, 8, gray(200));
    let adj = Layer::new_adjustment(0, b"Invert", crate::rt_core::doc::AdjustmentParams::Invert);
    let i = s.doc.add_layer(adj);
    assert_eq!((at(&s, 1, 1)[0], at(&s, 6, 1)[0]), (55, 205));
    s.doc.layers[i].flags.clipped = true;
    assert_eq!((at(&s, 1, 1)[0], at(&s, 6, 1)[0]), (55, 50), "a clipped adjustment changes only its base");
    s.doc.layers[i].opacity = 51;
    assert!(near(at(&s, 1, 1), [171, 171, 171, 255]));
    assert!(base > 0);
}

// ---------------------------------------------------------------------------------------
// Effects on a square from 20 to 40.

fn square() -> (StudioSession, u32) {
    let mut s = session(64, 64, gray(255));
    let id = add(&mut s, 20, 20, 20, 20, Rgba8::new(255, 0, 0, 255));
    (s, id)
}

fn style(s: &mut StudioSession, cmd: &str, p: Value) -> Value {
    s.dispatch(&format!("layer.layerStyle.{cmd}"), &p).unwrap()
}

#[test]
fn a_drop_shadow_and_an_outer_glow_show_together() {
    let (mut s, id) = square();
    style(&mut s, "dropShadow", json!({"layer": id, "angle": 180, "distance": 10, "size": 0, "opacity": 50, "blend": "normal"}));
    // The light comes from the left, so the shadow is on the right side.
    assert!(near(at(&s, 45, 30), [128, 128, 128, 255]));
    assert_eq!(at(&s, 51, 30), [255, 255, 255, 255]);
    assert_eq!(at(&s, 30, 30), [255, 0, 0, 255]);
    style(&mut s, "outerGlow", json!({"layer": id, "color": "#0000ff", "size": 4, "spread": 100, "opacity": 100, "blend": "normal", "range": 100}));
    assert_eq!(at(&s, 18, 30), [0, 0, 255, 255], "the glow");
    assert!(near(at(&s, 47, 30), [128, 128, 128, 255]), "the shadow is still visible");
}

#[test]
fn a_glow_has_its_strength_at_the_edge_and_a_blur_of_two_fifths_of_its_size() {
    // A large square, so that its other edges change nothing.
    let mut s = session(300, 300, Rgba8::white());
    let id = add(&mut s, 100, 50, 200, 200, Rgba8::black());
    let strength = |s: &StudioSession, d: u32| 1.0 - at(s, 100 - d, 150)[0] as f32 / 255.0;
    // The part of a normal distribution that is more than `x` standard deviations away.
    let tail = |x: f32| 1.0 / (1.0 + (1.5976 * x + 0.070565992 * x * x * x).exp());
    style(&mut s, "outerGlow", json!({"layer": id, "color": "#0000ff", "size": 40, "spread": 0, "opacity": 100, "blend": "normal", "range": 50}));
    assert!(strength(&s, 1) > 0.95, "{}", strength(&s, 1));
    for d in [5, 10, 20, 30] {
        let want = 2.0 * tail((d as f32 - 0.5) / 16.0);
        assert!((strength(&s, d) - want).abs() < 0.03, "{d}: {} and {want}", strength(&s, d));
    }
    // The range changes only the scale of these values.
    let half = strength(&s, 20);
    style(&mut s, "outerGlow", json!({"layer": id, "color": "#0000ff", "size": 40, "spread": 0, "opacity": 100, "blend": "normal", "range": 100}));
    assert!((strength(&s, 20) * 2.0 - half).abs() < 0.02, "{} {half}", strength(&s, 20));
}

#[test]
fn stroke_and_overlay_have_the_exact_geometry() {
    let (mut s, id) = square();
    style(&mut s, "stroke", json!({"layer": id, "size": 3, "color": [0, 128, 0]}));
    assert_eq!(at(&s, 17, 30), [0, 128, 0, 255]);
    assert_eq!(at(&s, 16, 30), [255, 255, 255, 255]);
    assert_eq!(at(&s, 20, 30), [255, 0, 0, 255]);
    style(&mut s, "colorOverlay", json!({"layer": id, "color": [0, 0, 255], "opacity": 50}));
    assert!(near(at(&s, 30, 30), [128, 0, 128, 255]));
    style(&mut s, "gradientOverlay", json!({"layer": id, "angle": 0, "enabled": true}));
    style(&mut s, "colorOverlay", json!({"layer": id, "enabled": false}));
    // The first pixel center is at 0.5 / 20 of the box.
    assert!(near(at(&s, 20, 30), [6, 6, 6, 255]), "{:?}", at(&s, 20, 30));
    assert!(near(at(&s, 39, 30), [249, 249, 249, 255]));
}

#[test]
fn effects_ignore_the_fill_opacity() {
    let (mut s, id) = square();
    style(&mut s, "stroke", json!({"layer": id, "size": 3}));
    layer(&mut s, id).fill_opacity = 0;
    assert_eq!(at(&s, 30, 30), [255, 255, 255, 255]);
    assert_eq!(at(&s, 18, 30), [0, 0, 0, 255]);
    layer(&mut s, id).opacity = 0;
    assert_eq!(at(&s, 18, 30), [255, 255, 255, 255]);
}

// ---------------------------------------------------------------------------------------
// Equal results for each way to draw.

/// A document with groups, clipping, masks, effects and an adjustment over several tiles.
fn complex() -> StudioSession {
    let mut s = session(300, 280, Rgba8::new(90, 120, 200, 255));
    let a = add(&mut s, 30, 40, 200, 150, Rgba8::new(240, 200, 40, 255));
    let b = add(&mut s, 100, 90, 180, 170, Rgba8::new(20, 160, 90, 200));
    let c = add(&mut s, 60, 60, 90, 180, Rgba8::new(200, 30, 60, 255));
    layer(&mut s, c).flags.clipped = true;
    layer(&mut s, c).blend = BlendMode::Overlay;
    layer(&mut s, b).blend = BlendMode::Dissolve;
    for name in commands::PRESETS {
        let id = add(&mut s, 10, 10, 40, 40, Rgba8::new(60, 60, 60, 255));
        layer(&mut s, id).offset_x = (id as i32 * 37) % 230;
        layer(&mut s, id).offset_y = (id as i32 * 53) % 210;
        style(&mut s, "applyPreset", json!({"layer": id, "name": name}));
    }
    style(&mut s, "satin", json!({"layer": a}));
    style(&mut s, "innerGlow", json!({"layer": a, "size": 20, "noise": 40}));
    style(&mut s, "bevelEmboss", json!({"layer": a, "technique": "chiselHard", "size": 12}));
    let g = group(&mut s, &[a, b, c]);
    layer(&mut s, g).blend = BlendMode::Normal;
    style(&mut s, "dropShadow", json!({"layer": g, "size": 30, "distance": 12, "noise": 20}));
    s
}

#[test]
fn full_region_cached_and_deep_results_are_equal() {
    let mut s = complex();
    let full = composite_output(&s);
    assert_eq!(composite_output(&s).data, full.data, "the second result comes from the cache");
    assert!(s.v5.compositor.cache.stats().hits > 0);
    s.v5.compositor.cache = Arc::new(Cache::new(0));
    assert_eq!(composite_output(&s).data, full.data, "without the cache");
    for (x, y, w, h) in [(0, 0, 300, 280), (17, 33, 120, 90), (127, 127, 2, 2), (250, 200, 400, 400), (-20, -20, 60, 60)] {
        let r = composite_region(&s, x, y, w, h);
        let (x0, y0) = (x.max(0) as u32, y.max(0) as u32);
        for py in 0..r.h {
            for px in 0..r.w {
                assert_eq!(r.get_pixel(px, py), full.get_pixel(x0 + px, y0 + py), "{x},{y} at {px},{py}");
            }
        }
    }
    let d = composite_output_deep(&s);
    for (p, q) in d.rgba.chunks_exact(4).zip(full.data.chunks_exact(4)) {
        assert!(p.iter().zip(q).all(|(v, w)| (v * 255.0 - *w as f32).abs() <= 0.51 || q[3] == 0), "{p:?} {q:?}");
    }
}

/// The canvas keeps its picture and draws only the part again that a stroke changed. The picture
/// must always be equal to one that is drawn without old data.
#[test]
fn a_picture_that_follows_the_edits_equals_a_new_one() {
    let mut s = session(300, 280, Rgba8::new(90, 120, 200, 255));
    let ids: Vec<u32> =
        (0..5u32).map(|i| add(&mut s, 20 + i * 30, 10 + i * 35, 130, 110, Rgba8::new(50 * i as u8, 90, 220 - 40 * i as u8, 210))).collect();
    layer(&mut s, ids[2]).flags.clipped = true;
    let g = group(&mut s, &ids[3..]);
    style(&mut s, "dropShadow", json!({"layer": g, "size": 12, "distance": 6}));
    let mut seed = 7u64;
    let mut random = |n: u32| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as u32 % n
    };
    let mut view = composite_view(&s);
    let (mut parts, mut complete) = (0, 0);
    for step in 0..200 {
        let id = ids[random(5) as usize];
        s.doc.active_layer = s.doc.find_layer_index(id).unwrap();
        match random(12) {
            // A brush changes the active layer or its mask, without a step in the history.
            0..=5 => {
                let (x, y) = (random(290), random(270));
                let (w, h) = ((1 + random(60)).min(300 - x), (1 + random(60)).min(280 - y));
                let c = Rgba8::new(random(256) as u8, random(256) as u8, random(256) as u8, random(256) as u8);
                let on_mask = random(2) == 0;
                let l = layer(&mut s, id);
                let on_mask = on_mask && l.has_mask;
                for py in y..y + h {
                    for px in x..x + w {
                        if on_mask { l.mask.set(px, py, c.a) } else { l.pixels.set_pixel(px, py, c) }
                    }
                }
                let (ox, oy) = if on_mask { (0, 0) } else { (l.offset_x, l.offset_y) };
                let before = view.data.clone();
                if update_view(&s, &mut view, x as i32 + ox, y as i32 + oy, w, h) {
                    parts += 1;
                } else {
                    assert!(view.data == before, "an update that is not possible changes nothing");
                    view = composite_view(&s);
                    complete += 1;
                }
            }
            kind => {
                match kind {
                    6 => {
                        s.push_history("Opacity");
                        layer(&mut s, id).opacity = random(256) as u8;
                    }
                    7 => {
                        s.push_history("Order");
                        let [a, b] = [ids[0], ids[1]].map(|id| s.doc.find_layer_index(id).unwrap());
                        s.doc.layers.swap(a, b);
                    }
                    8 => {
                        s.push_history("Mask");
                        layer(&mut s, id).mask = Mask8::new(300, 280, random(256) as u8);
                        layer(&mut s, id).has_mask = true;
                    }
                    9 => {
                        s.undo();
                    }
                    10 => {
                        style(&mut s, "stroke", json!({"layer": ids[1], "size": 3}));
                    }
                    _ => {
                        layer(&mut s, id).offset_x = random(60) as i32 - 30;
                        s.touch();
                    }
                }
                view = composite_view(&s);
            }
        }
        if step % 10 == 9 {
            let kept = std::mem::replace(&mut s.v5.compositor.cache, Arc::new(Cache::new(0)));
            assert!(view.data == composite_view(&s).data, "step {step}");
            s.v5.compositor.cache = kept;
        }
    }
    assert!(parts > 10 && complete > 10, "{parts} parts, {complete} complete pictures");
    assert!(!update_view(&s, &mut Surface::blank(10, 10), 0, 0, 10, 10), "the picture of another document");
}

#[test]
fn the_thread_count_does_not_change_the_result() {
    let mut s = complex();
    s.v5.compositor.cache = Arc::new(Cache::new(0));
    let run = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap().install(|| composite_output(&s).data);
    let one = run(1);
    assert_eq!(one, run(3));
    assert_eq!(one, run(7));
}

#[test]
fn old_effects_convert_and_keep_their_place() {
    let (mut s, id) = square();
    let e = &mut layer(&mut s, id).effects;
    (e.effects_enabled, e.drop_shadow_on) = (true, true);
    e.drop_shadow_color = Rgba8::new(0, 0, 0, 255);
    (e.drop_shadow_opacity, e.drop_shadow_dx, e.drop_shadow_dy, e.drop_shadow_blur) = (255, 6, 3, 0);
    e.outer_glow_color = Rgba8::new(0, 0, 255, 255);
    (e.outer_glow_opacity, e.outer_glow_radius) = (255, 6);
    assert_eq!(at(&s, 45, 42), [0, 0, 0, 255], "the shadow has the old offset");
    assert_eq!(at(&s, 46, 43), [255, 255, 255, 255]);
    // The glow is above the shadow, so it comes after the check of the shadow.
    layer(&mut s, id).effects.outer_glow_on = true;
    let glow = at(&s, 19, 30);
    assert!(glow[0] < 250 && glow[2] == 255, "the glow also shows: {glow:?}");
    for b in 0..=255u8 {
        assert_eq!(legacy::blur_of_size(legacy::size_of_blur(b)) / 2, b / 2, "{b}");
    }
}

// ---------------------------------------------------------------------------------------
// Commands and the project file.

#[test]
fn merge_flatten_and_rasterize_keep_the_picture() {
    let close = |a: &Surface, b: &Surface| a.data.iter().zip(&b.data).all(|(x, y)| x.abs_diff(*y) <= 1);
    for cmd in ["layer.flattenImage", "layer.mergeVisible", "layer.stampVisible"] {
        let mut s = complex();
        let before = composite_output(&s);
        s.dispatch(cmd, &json!({})).unwrap();
        assert!(close(&before, &composite_output(&s)), "{cmd}");
        assert!(s.undo());
        assert_eq!(composite_output(&s).data, before.data, "undo of {cmd}");
    }
    let (mut s, id) = square();
    style(&mut s, "stroke", json!({"layer": id, "size": 3}));
    let before = composite_output(&s);
    style(&mut s, "rasterize", json!({"layer": id}));
    assert!(close(&before, &composite_output(&s)));
    assert!(s.v5.compositor.styles.is_empty());
}

#[test]
fn groups_move_duplicate_and_delete_with_their_children() {
    let mut s = session(8, 8, gray(0));
    let (a, b) = (add(&mut s, 0, 0, 4, 4, gray(9)), add(&mut s, 0, 0, 4, 4, gray(8)));
    let g = group(&mut s, &[a, b]);
    style(&mut s, "stroke", json!({"layer": a, "size": 2}));
    let r = s.dispatch("layer.duplicateLayer", &json!({"layer": g})).unwrap();
    let copy = r["layers"][0].as_u64().unwrap() as u32;
    assert_eq!(s.doc.layers.len(), 7);
    assert_eq!(s.doc.layers.iter().filter(|l| l.parent_id == copy).count(), 2);
    assert_eq!(s.v5.compositor.styles.len(), 2, "the copy has its own style");
    assert!(s.dispatch("layer.moveToGroup", &json!({"layer": g, "group": g})).is_err());
    s.dispatch("layer.delete.layer", &json!({"layer": copy})).unwrap();
    assert_eq!(s.doc.layers.len(), 4);
    s.dispatch("layer.ungroupLayers", &json!({"layer": g})).unwrap();
    assert!(s.doc.layers.iter().all(|l| l.parent_id == 0));
}

#[test]
fn a_failed_command_changes_nothing() {
    let mut s = session(8, 8, gray(0));
    s.dirty = false;
    let n = s.past.len();
    for (cmd, p) in [
        ("layer.setOpacity", json!({"opacity": 300})),
        ("layer.setOpacity", json!({"layer": 99})),
        ("layer.setBlendMode", json!({"blend": "nope"})),
        ("layer.delete.layer", json!({})),
        ("layer.rename", json!({})),
        ("layer.mergeDown", json!({})),
        ("layer.layerMask.invert", json!({})),
        ("layer.layerMask.revealSelection", json!({})),
        ("layer.layerStyle.paste", json!({})),
        ("layer.layerStyle.stroke", json!({"size": "big"})),
        ("layer.layerStyle.applyPreset", json!({"name": "é"})),
        ("layer.layerStyle.set", json!({"style": 5})),
        ("layer.newFillLayer.pattern", json!({"pattern": "none"})),
    ] {
        assert!(s.dispatch(cmd, &p).is_err(), "{cmd}");
        assert_eq!((s.past.len(), s.dirty, s.doc.layers.len()), (n, false, 1), "{cmd}");
    }
}

#[test]
fn old_parameters_still_work() {
    let (mut s, id) = square();
    s.dispatch("layer.setBlendMode", &json!({"mode": 4})).unwrap();
    assert_eq!(layer(&mut s, id).blend, BlendMode::Multiply);
    assert_eq!(s.dispatch("layer.setOpacity", &json!({"opacity": 180})).unwrap()["opacity"], 180);
    for (cmd, on) in [("dropShadow", true), ("dropShadow", false)] {
        style(&mut s, cmd, json!({}));
        assert_eq!(layer(&mut s, id).effects.drop_shadow_on, on);
    }
    s.dispatch("layer.rename", &json!({"name": "Größe 層"})).unwrap();
    assert_eq!(layer(&mut s, id).name, "Größe 層".as_bytes());
}

#[test]
fn chunks_keep_all_settings_and_reject_damage() {
    let mut s = complex();
    let id = s.doc.layers[1].id;
    style(&mut s, "patternOverlay", json!({"layer": id}));
    style(&mut s, "globalLight", json!({"angle": 45}));
    let before = composite_output(&s);
    let chunks = s.v5.compositor.save_chunks();
    assert!(chunks.len() >= 2, "settings and one pattern");
    let mut state = State::default();
    state.load_chunks(&chunks).unwrap();
    assert_eq!(state.global_light, GlobalLight { angle_deg: 45.0, altitude_deg: 30.0 });
    s.v5.compositor = state;
    assert_eq!(composite_output(&s).data, before.data);
    for c in 0..chunks.len() {
        let len = chunks[c].data.len();
        for n in (0..len).step_by((len / 200).max(1)) {
            let mut bad = chunks.clone();
            bad[c].data.truncate(n);
            let mut state = State::default();
            assert!(state.load_chunks(&bad).is_err(), "block {c} with {n} bytes");
            assert!(state.styles.is_empty());
        }
    }
    let keep: HashMap<u32, LayerStyle> = s.v5.compositor.styles.clone();
    s.doc.layers.truncate(1);
    let doc = s.doc.clone_doc();
    s.v5.compositor.prune(&doc);
    assert!(!keep.is_empty() && s.v5.compositor.styles.is_empty());
}

#[test]
fn a_mask_with_a_density_and_a_soft_edge_can_go_into_the_pixels() {
    for command in ["image.mode.8BitsPerChannel", "image.mode.16BitsPerChannel"] {
        let mut s = session(60, 40, gray(255));
        s.dispatch(command, &json!({})).unwrap();
        let id = add(&mut s, 5, 5, 45, 30, Rgba8::new(200, 10, 90, 255));
        layer(&mut s, id).offset_x = 4;
        s.dispatch("select.rect", &json!({"x": 20, "y": 10, "w": 20, "h": 15})).unwrap();
        s.dispatch("layer.layerMask.revealSelection", &json!({"layer": id})).unwrap();
        s.dispatch("select.deselect", &json!({})).unwrap();
        s.dispatch("layer.layerMask.setOptions", &json!({"layer": id, "density": 70, "feather": 3})).unwrap();
        let before = composite_output(&s);
        assert!((1..254).contains(&before.get_pixel(20, 15).g), "the edge is soft");
        s.dispatch("layer.layerMask.apply", &json!({"layer": id})).unwrap();
        assert!(!layer(&mut s, id).has_mask);
        let after = composite_output(&s);
        let far = before.data.iter().zip(&after.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(far <= 1, "{command}: the picture differs by {far} levels");
        if command.contains("16") {
            // More than 256 opacities show that the layer keeps values between two 8-bit levels.
            let d = crate::studio5::deep::resolve(&s, id).unwrap();
            assert!(d.rgba.chunks_exact(4).any(|p| (p[3] * 255.0 - (p[3] * 255.0).round()).abs() > 0.05));
        }
    }
}
