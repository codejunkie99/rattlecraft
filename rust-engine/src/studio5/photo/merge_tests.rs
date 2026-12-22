//! Tests of the commands that join several photos.

use serde_json::json;

use super::testkit::{Scene, psnr};
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::Layer;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

fn session(images: Vec<Surface>) -> StudioSession {
    let mut s = StudioSession::new_blank("t", images[0].w, images[0].h, Rgba8::transparent());
    s.doc.layers.clear();
    for (i, p) in images.into_iter().enumerate() {
        let mut l = Layer::new_raster(0, format!("Photo {i}").as_bytes(), p.w, p.h, Rgba8::transparent());
        l.pixels = p;
        l.has_pixels = true;
        s.doc.add_layer(l);
    }
    s
}

fn view(dx: f64, dy: f64, w: usize, h: usize, light: f32) -> Surface {
    Scene(5).surface(w, h, |x, y| (x + dx, y + dy), |_, _, v| v * light)
}

#[test]
fn the_panorama_command_joins_layers_and_has_an_undo_step() {
    let mut s = session(vec![view(0.0, 0.0, 240, 200, 1.0), view(130.0, 6.0, 240, 200, 0.8)]);
    let r = s.dispatch("image.panoramaStitch", &json!({"projection": "reposition", "crop": true})).unwrap();
    assert_eq!((r["images"].as_u64(), r["projection"].as_str()), (Some(2), Some("reposition")));
    let (w, h) = (s.doc.w, s.doc.h);
    assert!((366..=371).contains(&w) && (190..=201).contains(&h), "{w} x {h}");
    assert!(s.doc.layers[0].pixels.data.chunks_exact(4).all(|p| p[3] == 255));
    assert!(s.undo());
    assert_eq!((s.doc.w, s.doc.layers.len()), (240, 2));
    // Layers with masks show the same picture as one layer.
    let one = s.dispatch("image.panoramaStitch", &json!({"projection": "reposition"})).map(|_| s.composite_rgba()).unwrap();
    s.undo();
    s.dispatch("image.panoramaStitch", &json!({"projection": "reposition", "output": "layers"})).unwrap();
    assert_eq!(s.doc.layers.len(), 2);
    assert!(s.doc.layers.iter().all(|l| l.has_mask));
    let q = psnr(&one, &s.composite_rgba(), 2);
    assert!(q > 45.0, "{q}");
}

#[test]
fn auto_align_moves_the_second_layer_to_the_first() {
    let mut s = session(vec![view(0.0, 0.0, 220, 180, 1.0), view(9.0, -7.0, 220, 180, 1.0)]);
    let ids: Vec<u32> = s.doc.layers.iter().map(|l| l.id).collect();
    let r = s.dispatch("edit.autoAlignLayers", &json!({"projection": "reposition", "reference": ids[0]})).unwrap();
    assert_eq!(r["reference"].as_u64(), Some(ids[0] as u64));
    let (a, b) = (&s.doc.layers[0], &s.doc.layers[1]);
    let mut worst = 0;
    for y in 20..160i32 {
        for x in 20..200i32 {
            let p = a.pixels.get_pixel((x - a.offset_x) as u32, (y - a.offset_y) as u32);
            let q = b.pixels.get_pixel((x - b.offset_x) as u32, (y - b.offset_y) as u32);
            worst = worst.max((p.g as i32 - q.g as i32).abs());
        }
    }
    assert!(worst < 24, "{worst}");
    s.doc.layers[1].flags.locked_all = true;
    let labels = s.history_labels.len();
    assert!(s.dispatch("edit.autoAlignLayers", &json!({})).unwrap_err().contains("locked"));
    assert_eq!(s.history_labels.len(), labels);
}

#[test]
fn hdr_merge_finds_the_radiance_of_a_series() {
    let light = |x: f64| 0.02 * (x / 200.0 * 8.0).exp2() as f32;
    let shot = |k: f32| Scene(9).surface(200, 120, |x, y| (x, y), move |x, _, v| (v * light(x) * k).min(1.0));
    let mut s = session(vec![shot(0.25), shot(1.0), shot(4.0)]);
    let r = s.dispatch("image.hdrMerge", &json!({"exposures": [-2, 0, 2], "deghost": "none"})).unwrap();
    assert_eq!((r["bitDepth"].as_u64(), r["layers"].as_u64(), s.bit_depth), (Some(32), Some(3), BitDepth::F32));
    let id = s.doc.layers[0].id;
    let d = s.v5.deep.layers[&id].clone();
    let (mut e, mut n) = (0.0f64, 0.0f64);
    for y in (4..116).step_by(3) {
        for x in (4..196).step_by(3) {
            let want = Scene(9).at(x as f64, y as f64)[1] * light(x as f64);
            let got = d.rgba[(y * 200 + x) * 4 + 1];
            // The darkest image shows light up to 4.
            if (0.02..3.4).contains(&want) {
                e += ((got / want) as f64).log2().powi(2);
                n += 1.0;
            }
        }
    }
    let stops = (e / n).sqrt();
    assert!(n > 500.0 && stops < 0.06, "{stops} stops for {n} pixels");
    assert!(d.rgba.iter().any(|v| *v > 1.5));
    s.undo();
    for tone in super::hdr::TONES {
        s.dispatch("image.hdrMerge", &json!({"tone": tone, "deghost": "high"})).unwrap();
        let p = s.composite_rgba();
        let mean = p.data.chunks_exact(4).map(|p| p[1] as f64).sum::<f64>() / (p.w * p.h) as f64;
        assert!((40.0..215.0).contains(&mean), "{tone}: {mean}");
        s.undo();
    }
    s.dispatch("image.hdrMerge", &json!({"method": "fusion"})).unwrap();
    assert_eq!(s.doc.layers.len(), 4);
    for bad in [json!({"exposures": [1, 2]}), json!({"times": [0, 1, 2]}), json!({"tone": "x"}), json!({"method": 3})] {
        assert!(s.dispatch("image.hdrMerge", &bad).is_err(), "{bad}");
    }
}

#[test]
fn the_ghost_removal_keeps_the_object_of_the_reference() {
    let shot = |k: f32, object: f64| {
        Scene(9).surface(
            160,
            120,
            |x, y| (x, y),
            move |x, y, v| if (x - object).abs() < 12.0 && (y - 60.0).abs() < 12.0 { (0.9 * k).min(1.0) } else { (v * 0.3 * k).min(1.0) },
        )
    };
    let images = || vec![shot(0.5, 40.0), shot(1.0, 70.0), shot(2.0, 110.0)];
    let at = |v: serde_json::Value, x: usize| {
        let mut s = session(images());
        s.dispatch("image.hdrMerge", &v).unwrap();
        s.v5.deep.layers[&s.doc.layers[0].id].rgba[(60 * 160 + x) * 4 + 1]
    };
    let clean = at(json!({"exposures": [-1, 0, 1], "align": false, "deghost": "high"}), 40);
    let ghost = at(json!({"exposures": [-1, 0, 1], "align": false, "deghost": "none"}), 40);
    let want = Scene(9).at(40.0, 60.0)[1] * 0.3;
    assert!((clean - want).abs() < 0.04, "{clean} {want}");
    assert!((ghost - want).abs() > (clean - want).abs());
}

#[test]
fn the_focus_stack_takes_the_sharp_half_of_each_photo() {
    let sharp = Scene(3).image(200, 120);
    let soft = crate::studio5::photo::develop::Frame::from_surface(&sharp);
    let blurred = {
        let f = crate::studio5::photo::develop::Frame { rgb: soft.rgb.map(|p| super::plane::gaussian(&p, 3.0)), alpha: None };
        super::source::encode_frame(&f).to_surface()
    };
    let half = |left: bool| {
        let mut o = blurred.clone_surface();
        for (i, (o, p)) in o.data.chunks_exact_mut(4).zip(sharp.data.chunks_exact(4)).enumerate() {
            if (i % 200 < 100) == left {
                o.copy_from_slice(p);
            }
        }
        o
    };
    let mut s = session(vec![half(true), half(false)]);
    let r = s.dispatch("image.focusStack", &json!({"align": false})).unwrap();
    assert_eq!((r["layers"].as_u64(), s.doc.layers.len()), (Some(2), 3));
    let q = psnr(&s.doc.layers[2].pixels, &sharp, 2);
    let before = psnr(&half(true), &sharp, 2);
    assert!(q > before + 6.0 && q > 32.0, "{before} -> {q}");
    assert!(s.undo());
    s.dispatch("edit.autoBlendLayers", &json!({"mode": "stack"})).unwrap();
    assert!(s.doc.layers.iter().all(|l| l.has_mask));
}

#[test]
fn the_commands_need_two_images() {
    for id in ["image.panoramaStitch", "image.hdrMerge", "image.focusStack", "edit.autoAlignLayers", "edit.autoBlendLayers"] {
        let mut s = session(vec![view(0.0, 0.0, 64, 48, 1.0)]);
        let e = s.dispatch(id, &json!({})).unwrap_err();
        assert!(e.contains("at least 2"), "{id}: {e}");
        assert_eq!((s.doc.layers.len(), s.dirty, s.past.len()), (1, false, 0));
    }
}
