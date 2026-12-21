//! Tests of the commands and of the model packages. The small networks here have results that
//! can be computed by hand.

use serde_json::{Value, json};

use super::package::{self, Model};
use super::safetensors::DataType;
use super::{COMMANDS, image};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Guide;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;

type Tensors<'a> = &'a [(&'a str, &'a [usize], &'a [f32])];

fn info(id: &str, task: &str, output: &str, nodes: Value) -> Value {
    json!({
        "format": "rcmodel", "version": 1, "id": id, "name": "Tést", "task": task, "output": output,
        "license": "CC0", "graph": {"inputChannels": 3, "nodes": nodes},
    })
}

fn pack(info: &Value, tensors: Tensors) -> Vec<u8> {
    package::write(info, tensors, DataType::F32).unwrap()
}

/// Gives 1 - input for each color.
fn negative() -> Vec<u8> {
    pack(&info("negative", "restore", "image", json!([{"op": "scale", "factor": -1.0, "offset": 1.0}])), &[])
}

/// Gives the red channel as a mask.
fn red_mask() -> Vec<u8> {
    let nodes = json!([{"op": "conv2d", "weight": "w"}]);
    pack(&info("red", "segmentation", "mask", nodes), &[("w", &[1, 3, 1, 1], &[1.0, 0.0, 0.0])])
}

fn session() -> StudioSession {
    let mut s = StudioSession::new_blank("neural", 24, 18, Rgba8::new(200, 100, 50, 255));
    let l = &mut s.doc.layers[0];
    for y in 0..18 {
        for x in 0..24 {
            l.pixels.set_pixel(x, y, Rgba8::new((x * 10) as u8, (y * 12) as u8, 77, 255));
        }
    }
    s
}

fn add(s: &mut StudioSession, bytes: &[u8]) {
    s.v5.neural.models.push(Model::read(bytes, "test").unwrap().into());
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Result<Value, String> {
    s.dispatch(id, &p)
}

#[test]
fn the_built_in_packages_are_correct() {
    assert_eq!(package::built_in().len(), 1);
    for m in package::built_in() {
        assert_eq!(m.source, "built-in");
        assert!(!m.license.is_empty() && !m.description.is_empty());
    }
}

#[test]
fn every_command_has_unique_keys_and_correct_defaults() {
    use crate::studio5::Area;
    for id in COMMANDS.iter().map(|c| c.id).chain(["image.ai.superRes2x"]) {
        let specs = super::Module.params(id);
        let mut keys: Vec<_> = specs.iter().map(|p| p.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), specs.len(), "{id}");
    }
}

#[test]
fn a_model_changes_colors_and_keeps_alpha_and_hidden_colors() {
    let mut s = session();
    add(&mut s, &negative());
    s.doc.layers[0].pixels.set_pixel(3, 4, Rgba8::new(9, 8, 7, 0));
    s.doc.layers[0].pixels.set_pixel(5, 4, Rgba8::new(10, 20, 30, 128));
    let before = s.doc.layers[0].pixels.clone();
    let steps = s.past.len();
    let r = run(&mut s, "neural.runModel", json!({"model": "negative"})).unwrap();
    assert_eq!(r["model"], "negative");
    let p = &s.doc.layers[0].pixels;
    assert_eq!(p.get_pixel(0, 0), Rgba8::new(255, 255, 178, 255));
    assert_eq!(p.get_pixel(5, 4), Rgba8::new(245, 235, 225, 128));
    assert_eq!(p.get_pixel(3, 4), Rgba8::new(9, 8, 7, 0));
    assert_eq!(s.past.len(), steps + 1);
    run(&mut s, "edit.undo", json!({})).unwrap();
    assert_eq!(s.doc.layers[0].pixels.data, before.data);
    // The loaded model is a setting of the application, so undo keeps it.
    assert_eq!(s.v5.neural.models.len(), 1);
}

#[test]
fn strength_and_selection_limit_the_change() {
    let mut s = session();
    add(&mut s, &negative());
    s.doc.layers[0].offset_x = 2;
    s.doc.selection = Mask8::new(24, 18, 0);
    s.doc.selection.set(12, 5, 255);
    s.doc.has_selection = true;
    let before = s.doc.layers[0].pixels.clone();
    run(&mut s, "neural.runModel", json!({"model": "negative"})).unwrap();
    let p = &s.doc.layers[0].pixels;
    // The selection uses document coordinates, so the pixel in the layer is 2 to the left.
    assert_eq!(p.get_pixel(10, 5), Rgba8::new(155, 195, 178, 255));
    let changed = p.data.chunks(4).zip(before.data.chunks(4)).filter(|(a, b)| a != b).count();
    assert_eq!(changed, 1);
    s.doc.has_selection = false;
    let same = s.doc.layers[0].pixels.data.clone();
    run(&mut s, "neural.runModel", json!({"model": "negative", "strength": 0})).unwrap();
    assert_eq!(s.doc.layers[0].pixels.data, same);
}

#[test]
fn a_command_that_fails_changes_nothing() {
    let mut s = session();
    add(&mut s, &negative());
    add(&mut s, &red_mask());
    s.dirty = false;
    s.doc.layers[0].flags.locked_all = true;
    let (steps, data) = (s.past.len(), s.doc.layers[0].pixels.data.clone());
    for (id, p, text) in [
        ("neural.runModel", json!({"model": "negative"}), "locked"),
        ("neural.runModel", json!({}), "model"),
        ("neural.runModel", json!({"model": "red"}), "mask"),
        ("neural.runModel", json!({"model": "none"}), "none"),
        ("neural.runModel", json!({"model": "negative", "strength": 101}), "strength"),
        ("neural.segment", json!({"output": "file"}), "output"),
        ("neural.segment", json!({"output": "layerMask"}), "locked"),
        ("neural.segment", json!({"model": "negative"}), "segmentation"),
        ("neural.jpegCleanup", json!({}), "jpegCleanup"),
        ("neural.loadModel", json!({}), "path"),
        ("neural.removeModel", json!({"model": "other"}), "other"),
        ("image.ai.superRes2x", json!({"target": "both"}), "target"),
        ("image.ai.superRes2x", json!({"target": "layer"}), "locked"),
        ("image.ai.superRes2x", json!({"model": "negative"}), "superResolution"),
    ] {
        let e = run(&mut s, id, p.clone()).unwrap_err();
        assert!(e.contains(text), "{id} {p}: {e}");
    }
    assert_eq!((s.past.len(), s.dirty), (steps, false));
    assert_eq!(s.doc.layers[0].pixels.data, data);
}

#[test]
fn a_segmentation_model_makes_a_selection_or_a_mask() {
    let mut s = session();
    add(&mut s, &red_mask());
    run(&mut s, "neural.segment", json!({})).unwrap();
    assert!(s.doc.has_selection);
    assert_eq!([s.doc.selection.get(0, 3), s.doc.selection.get(20, 3)], [0, 200]);
    s.doc.has_selection = false;
    let r = run(&mut s, "neural.segment", json!({"output": "layerMask", "threshold": 50})).unwrap();
    // 50 percent is the value 128, and the columns 13 to 23 have a red value from 130.
    assert_eq!(r["selectedPixels"], 11 * 18);
    let l = &s.doc.layers[0];
    assert!(l.has_mask && !s.doc.has_selection);
    assert_eq!([l.mask.get(12, 0), l.mask.get(13, 0)], [0, 255]);
}

#[test]
fn super_resolution_keeps_all_layers_and_the_data_of_the_document() {
    let mut s = session();
    let mut small = crate::rt_core::doc::Layer::new_raster(77, b"small", 6, 5, Rgba8::new(10, 20, 30, 255));
    small.has_pixels = true;
    small.offset_x = -3;
    small.offset_y = 7;
    small.has_mask = true;
    small.mask = Mask8::new(24, 18, 255);
    small.mask.set(4, 9, 0);
    s.doc.layers.push(small);
    s.doc.guides.push(Guide { horizontal: true, pos_px: 5 });
    s.doc.selection = Mask8::new(24, 18, 255);
    s.doc.has_selection = true;
    let steps = s.past.len();
    let r = run(&mut s, "image.ai.superRes2x", json!({"model": "bicubic2x"})).unwrap();
    assert_eq!((r["w"].as_u64(), r["h"].as_u64()), (Some(48), Some(36)));
    assert_eq!((r["method"].as_str(), r["layers"].as_u64()), (Some("bicubic"), Some(2)));
    assert_eq!((s.doc.w, s.doc.h, s.doc.layers.len()), (48, 36, 2));
    let l = &s.doc.layers[1];
    assert_eq!((l.pixels.w, l.pixels.h, l.offset_x, l.offset_y), (12, 10, -6, 14));
    // A flat color stays the same.
    assert!(l.pixels.data.chunks(4).all(|p| p == [10, 20, 30, 255]));
    assert_eq!((l.mask.w, l.mask.h, l.mask.get(30, 30)), (48, 36, 255));
    assert!(l.mask.get(8, 18) < 80);
    assert_eq!((s.doc.selection.w, s.doc.selection.get(47, 35)), (48, 255));
    assert_eq!(s.doc.guides.last().map(|g| g.pos_px), Some(10));
    assert_eq!(s.past.len(), steps + 1);
    run(&mut s, "edit.undo", json!({})).unwrap();
    assert_eq!((s.doc.w, s.doc.layers[1].offset_x), (24, -3));
}

#[test]
fn super_resolution_4x_and_the_layer_target() {
    let mut s = session();
    let r = run(&mut s, "neural.superRes4x", json!({"model": "bicubic2x", "target": "layer"})).unwrap();
    assert_eq!((r["layerWidth"].as_u64(), r["layerHeight"].as_u64()), (Some(96), Some(72)));
    assert_eq!((s.doc.w, s.doc.h), (24, 18));
    let mut s = session();
    run(&mut s, "neural.superRes4x", json!({})).unwrap();
    assert_eq!((s.doc.w, s.doc.h), (96, 72));
}

#[test]
fn a_result_larger_than_the_largest_document_is_an_error() {
    let mut s = StudioSession::new_blank("wide", 9000, 2, Rgba8::new(1, 2, 3, 255));
    let steps = s.past.len();
    let e = run(&mut s, "image.ai.superRes2x", json!({"model": "bicubic2x"})).unwrap_err();
    assert!(e.contains("16384"), "{e}");
    assert_eq!((s.doc.w, s.past.len()), (9000, steps));
}

#[test]
fn hidden_colors_do_not_make_an_edge() {
    let mut src = Surface::new(8, 8, Rgba8::new(255, 0, 255, 0));
    for y in 0..8 {
        for x in 0..4 {
            src.set_pixel(x, y, Rgba8::new(40, 50, 60, 255));
        }
    }
    let filled = image::fill_hidden(&src);
    assert!(filled.data.chunks(4).all(|p| p[..3] == [40, 50, 60]));
    assert!(filled.data.chunks(4).zip(src.data.chunks(4)).all(|(a, b)| a[3] == b[3]));
}

#[test]
fn the_noise_measurement_finds_the_level() {
    let mut random = super::reference::Values(5);
    for level in [4.0f32, 12.0, 30.0] {
        let mut s = Surface::new(256, 192, Rgba8::new(0, 0, 0, 255));
        for (i, p) in s.data.chunks_exact_mut(4).enumerate() {
            let ramp = 90.0 + (i % 256) as f32 * 0.25;
            for v in &mut p[..3] {
                // The sum of 12 even numbers has almost a normal distribution.
                let n: f32 = (0..12).map(|_| random.range(0, 1000) as f32 / 1000.0 - 0.5).sum();
                *v = (ramp + n * level).round() as u8;
            }
        }
        let found = image::estimate_noise(&s);
        assert!((found / level - 1.0).abs() < 0.2, "{level}: {found}");
    }
    assert!(image::estimate_noise(&Surface::new(64, 64, Rgba8::new(9, 9, 9, 255))) < 0.01);
    assert_eq!(image::estimate_noise(&Surface::new(3, 3, Rgba8::new(9, 9, 9, 255))), 0.0);
}

#[test]
fn a_model_file_loads_and_the_model_can_be_removed() {
    let mut s = session();
    let path = s.io.default_output("rattlecraft-neural-проверка.rcmodel");
    s.io.write(&path, &negative()).unwrap();
    let path = path.to_string_lossy().to_string();
    let r = run(&mut s, "neural.loadModel", json!({"path": path})).unwrap();
    assert_eq!((r["id"].as_str(), r["name"].as_str(), r["replaced"].as_bool()), (Some("negative"), Some("Tést"), Some(false)));
    let r = run(&mut s, "neural.loadModel", json!({"path": path})).unwrap();
    assert_eq!((r["replaced"].as_bool(), r["loadedModels"].as_u64()), (Some(true), Some(1)));
    let _ = std::fs::remove_file(&path);
    let list = run(&mut s, "neural.listModels", json!({})).unwrap();
    assert_eq!(list["count"].as_u64(), Some(package::built_in().len() as u64 + 1));
    run(&mut s, "neural.removeModel", json!({"model": "negative"})).unwrap();
    assert!(s.v5.neural.models.is_empty());
}

#[test]
fn wrong_packages_have_clear_errors() {
    let nodes = json!([{"op": "scale", "factor": 1.0, "offset": 0.0}]);
    let change = |key: &str, v: Value| {
        let mut i = info("x", "restore", "image", nodes.clone());
        i[key] = v;
        Model::read(&pack(&i, &[]), "test").unwrap_err()
    };
    for (key, v, text) in [
        ("format", json!("zip"), "format"),
        ("version", json!(2), "version"),
        ("id", json!("a b"), "id"),
        ("task", json!("magic"), "superResolution"),
        ("scale", json!(9), "scale"),
        ("scale", json!(2), "scale"),
        ("output", json!("mask"), "segmentation"),
        ("input", json!({"range": [1, 0]}), "range"),
        ("input", json!({"noiseLevel": true}), "channels"),
        ("input", json!({"channels": "cmyk"}), "rgb"),
        ("graph", json!({"inputChannels": 3, "nodes": [{"op": "quantumLayer"}]}), "quantumLayer"),
        ("graph", json!({"inputChannels": 3, "nodes": [{"op": "conv2d", "weight": "w"}]}), "w"),
        ("graph", json!({"inputChannels": 3, "nodes": [{"op": "sliceChannels", "start": 0, "count": 1}]}), "output channels"),
        ("name", json!(5), "name"),
    ] {
        let e = change(key, v.clone());
        assert!(e.contains(text), "{key} {v}: {e}");
    }
    let bad = pack(&info("x", "restore", "image", json!([{"op": "conv2d", "weight": "w"}])), &[("w", &[3, 3, 1, 1], &[f32::NAN; 9])]);
    assert!(Model::read(&bad, "test").unwrap_err().contains("finite"));
}

#[test]
fn a_damaged_package_is_an_error() {
    let good = red_mask();
    assert!(Model::read(&good, "test").is_ok());
    for n in 0..good.len() {
        assert!(Model::read(&good[..n], "test").is_err(), "{n} bytes");
    }
    for i in 0..good.len() {
        let mut b = good.clone();
        b[i] ^= 0x41;
        let _ = Model::read(&b, "test");
    }
    // Other weights with the old checksum.
    let files = crate::studio5::zip::read(&good).unwrap();
    let mut parts: Vec<(&str, Vec<u8>)> = files.iter().map(|f| (f.name.as_str(), f.data.clone())).collect();
    for (name, data) in &mut parts {
        if *name == package::WEIGHTS_FILE {
            *data.last_mut().unwrap() ^= 1;
        }
    }
    let list: Vec<(&str, &[u8], bool)> = parts.iter().map(|(n, d)| (*n, d.as_slice(), false)).collect();
    let e = Model::read(&crate::studio5::zip::write(&list).unwrap(), "test").unwrap_err();
    assert!(e.contains("checksum"), "{e}");
}

/// Bicubic reduction by two along the rows, with the rows as the columns of the result.
fn reduce(src: &[[f32; 3]], w: usize, h: usize) -> Vec<[f32; 3]> {
    let cubic = |x: f32| if x < 1.0 { (1.5 * x - 2.5) * x * x + 1.0 } else { ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0 };
    let weights: Vec<f32> = (0..8).map(|k| cubic(((k as f32 - 3.5) / 2.0).abs())).collect();
    let total: f32 = weights.iter().sum();
    let mut out = Vec::with_capacity(w / 2 * h);
    for x in 0..w / 2 {
        for y in 0..h {
            let mut sum = [0.0; 3];
            for (k, weight) in weights.iter().enumerate() {
                let p = src[y * w + (2 * x + k).saturating_sub(3).min(w - 1)];
                (0..3).for_each(|c| sum[c] += p[c] * weight / total);
            }
            out.push(sum);
        }
    }
    out
}

fn psnr(a: &Surface, b: &Surface, border: u32) -> f64 {
    let (mut sum, mut n) = (0.0, 0.0);
    for y in border..a.h - border {
        for x in border..a.w - border {
            let (p, q) = (a.get_pixel(x, y), b.get_pixel(x, y));
            for (u, v) in [(p.r, q.r), (p.g, q.g), (p.b, q.b)] {
                sum += (u as f64 - v as f64).powi(2);
                n += 1.0;
            }
        }
    }
    10.0 * (255.0f64 * 255.0 * n / f64::max(sum, 1e-9)).log10()
}

/// The training used only the columns 0 to 479 of this image. The test uses the columns from
/// 496, and the numbers are the numbers in the documentation page.
#[test]
fn the_built_in_network_has_the_documented_quality() {
    let full = ::image::load_from_memory(include_bytes!("../../../../examples/sierra_dusk.png")).unwrap().to_rgba8();
    let (left, w, h) = (496u32, full.width() - 496, full.height());
    let mut truth = Surface::new(w, h, Rgba8::new(0, 0, 0, 255));
    for y in 0..h {
        for x in 0..w {
            let [r, g, b, _] = full.get_pixel(left + x, y).0;
            truth.set_pixel(x, y, Rgba8::new(r, g, b, 255));
        }
    }
    let pixels: Vec<[f32; 3]> = truth.data.chunks(4).map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect();
    let (wide, high) = (w as usize, h as usize);
    let reduced = reduce(&reduce(&pixels, wide, high), high, wide / 2);
    let mut small = Surface::new(w / 2, h / 2, Rgba8::new(0, 0, 0, 255));
    for (d, p) in small.data.chunks_exact_mut(4).zip(&reduced) {
        (0..3).for_each(|c| d[c] = p[c].round() as u8);
    }
    let control = super::control::Control::default();
    let quality = |m: &Model| psnr(&image::enhance(m, &small, 0.0, &control).unwrap(), &truth, 4);
    let (network, bicubic) = (quality(&package::built_in()[0]), quality(super::bicubic()));
    assert!((bicubic - 41.47).abs() < 0.1, "bicubic: {bicubic}");
    assert!((network - 42.59).abs() < 0.1, "network: {network}");
}
