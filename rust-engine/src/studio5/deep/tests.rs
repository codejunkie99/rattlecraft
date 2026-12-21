//! Tests of the commands through `StudioSession::dispatch`.

use serde_json::{Value, json};

use super::pixels::{Transfer, decode, round16};
use super::*;
use crate::rt_core::raster::Mask8;
use crate::studio5::{AreaState, SaveRequest};

const W: u32 = 512;
const H: u32 = 16;

fn at(x: u32, y: u32) -> [f32; 4] {
    [x as f32 * 128.0 / 65535.0, (65535 - x * 100 - y) as f32 / 65535.0, (9000 + x * 31 + y * 700) as f32 / 65535.0, 1.0]
}

/// A document with colors that need more than 8 bits.
fn deep(depth: BitDepth) -> StudioSession {
    let mut s = StudioSession::new_blank("t", W, H, Rgba8::white());
    if depth != BitDepth::U8 {
        run(&mut s, if depth == BitDepth::U16 { "image.mode.16BitsPerChannel" } else { "image.mode.32BitsPerChannel" }, json!({}));
    }
    let mut v = Vec::new();
    for y in 0..H {
        for x in 0..W {
            let c = at(x, y);
            v.extend(if Transfer::of(depth) == Transfer::Linear { [decode(c[0]), decode(c[1]), decode(c[2]), 1.0] } else { c });
        }
    }
    store(&mut s, 1, DeepBuffer::new(W, H, v).unwrap()).unwrap();
    s
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    match s.dispatch(id, &p) {
        Ok(v) => v,
        Err(e) => panic!("{id} {p}: {e}"),
    }
}

fn pixels(s: &StudioSession) -> Vec<f32> {
    resolve(s, 1).unwrap().rgba.to_vec()
}

fn levels(v: &[f32], channel: usize) -> usize {
    let mut l: Vec<u16> = v.iter().skip(channel).step_by(4).map(|v| round16(*v)).collect();
    l.sort_unstable();
    l.dedup();
    l.len()
}

/// A command that fails must not change the document, the history or `dirty`.
fn fails(s: &mut StudioSession, id: &str, p: Value) -> String {
    let before = (s.doc.layers.iter().map(|l| l.pixels.data.clone()).collect::<Vec<_>>(), s.history_labels.len(), s.dirty, badge(s));
    let e = s.dispatch(id, &p).expect_err(&format!("{id} {p}"));
    let after = (s.doc.layers.iter().map(|l| l.pixels.data.clone()).collect::<Vec<_>>(), s.history_labels.len(), s.dirty, badge(s));
    assert!(before == after, "{id} {p} changed the document");
    e
}

#[test]
fn a_16_bit_gradient_keeps_more_than_256_levels_after_two_edits() {
    let mut s = deep(BitDepth::U16);
    run(&mut s, "edit.deep.gradientFill", json!({"startColor": "#102030", "endColor": "#f0e0d0"}));
    assert_eq!(levels(&pixels(&s), 0), W as usize);
    run(&mut s, "image.deep.levels", json!({"inBlack": 10, "inWhite": 245, "gamma": 1.3}));
    run(&mut s, "filter.deep.gaussianBlur", json!({"radius": 1.5}));
    let n = levels(&pixels(&s), 0);
    assert!(n > 500, "{n} levels");
    // The 8-bit copy is the rounded deep image.
    let image = resolve(&s, 1).unwrap().to_surface(Transfer::Encoded);
    assert_eq!(image.data, s.doc.layers[0].pixels.data);
}

#[test]
fn depth_changes_keep_the_image() {
    for id in ["image.mode.16BitsPerChannel", "image.mode.32BitsPerChannel"] {
        let mut s = StudioSession::new_showcase_doc();
        let before: Vec<Vec<u8>> = s.doc.layers.iter().map(|l| l.pixels.data.clone()).collect();
        run(&mut s, id, json!({}));
        run(&mut s, "image.mode.8BitsPerChannel", json!({}));
        for (l, b) in s.doc.layers.iter().zip(&before) {
            assert!(l.pixels.data == *b, "{id}: layer {}", l.id);
        }
    }
    // 16 to 32 to 16 bits restores each code.
    let mut s = deep(BitDepth::U16);
    let codes = |s: &StudioSession| pixels(s).iter().map(|v| round16(*v)).collect::<Vec<u16>>();
    let before = codes(&s);
    run(&mut s, "image.mode.32BitsPerChannel", json!({}));
    assert_eq!(badge(&s), "RGB/32F");
    run(&mut s, "image.mode.16BitsPerChannel", json!({}));
    assert!(codes(&s) == before);
    assert_eq!(run(&mut s, "image.mode.16BitsPerChannel", json!({}))["changed"], json!(false));
}

#[test]
fn undo_restores_deep_pixels_and_the_mode() {
    // The test restores the area state itself, so it does not depend on the history format.
    for (id, p) in [
        ("image.deep.exposure", json!({"exposure": 1.0})),
        ("image.mode.lab", json!({})),
        ("image.mode.indexed", json!({})),
        ("image.mode.32BitsPerChannel", json!({})),
    ] {
        let mut s = deep(BitDepth::U16);
        let before = pixels(&s);
        let snapshot = s.v5.deep.clone();
        run(&mut s, id, p);
        assert!(badge(&s) != "RGB/16" || pixels(&s) != before, "{id}");
        assert!(s.undo());
        s.v5.deep.restore_from(&snapshot);
        assert_eq!(badge(&s), "RGB/16", "{id}");
        assert!(pixels(&s) == before, "{id}");
        sync(&mut s).unwrap();
        assert_eq!((s.color_mode, s.bit_depth), (ColorMode::Rgb, BitDepth::U16), "{id}");
        assert!(pixels(&s) == before, "{id}");
    }
}

#[test]
fn native_channels_do_not_drift_in_repeated_conversions() {
    for id in ["image.mode.cmyk", "image.mode.lab"] {
        let mut s = deep(BitDepth::U16);
        run(&mut s, id, json!({}));
        let first = resolve_native(&s, 1).unwrap();
        for depth in ["32", "16", "32", "16"] {
            run(&mut s, &format!("image.mode.{depth}BitsPerChannel"), json!({}));
        }
        assert!(resolve_native(&s, 1).unwrap() == first, "{id}: depth");
        for _ in 0..3 {
            run(&mut s, "image.mode.rgb", json!({}));
            run(&mut s, id, json!({}));
        }
        let last = resolve_native(&s, 1).unwrap();
        let (a, b) = (first.to_planes(), last.to_planes());
        let error = a.data.iter().zip(&b.data).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(error < if id == "image.mode.lab" { 0.0005 } else { 0.02 }, "{id}: {error}");
    }
}

#[test]
fn lab_and_gray_have_the_known_values() {
    let mut s = StudioSession::new_blank("t", 3, 1, Rgba8::white());
    s.doc.layers[0].pixels.data = vec![255, 0, 0, 255, 255, 255, 255, 255, 119, 119, 119, 255];
    run(&mut s, "image.mode.lab", json!({}));
    let p = resolve_native(&s, 1).unwrap().to_planes();
    // sRGB red is L 54.29, a 80.80, b 69.89 for D50.
    let lab = [p.data[0] * 100.0, p.data[1] * 255.0 - 128.0, p.data[2] * 255.0 - 128.0];
    assert!((lab[0] - 54.29).abs() < 0.3 && (lab[1] - 80.8).abs() < 0.6 && (lab[2] - 69.9).abs() < 0.6, "{lab:?}");
    assert_eq!((p.data[4], channel_names(&s)), (1.0, vec!["Lightness".to_string(), "a".into(), "b".into()]));
    for method in ["luminance", "luma", "average", "lightness"] {
        let mut s = StudioSession::new_blank("t", 2, 1, Rgba8::white());
        s.doc.layers[0].pixels.data = vec![0, 0, 0, 255, 90, 90, 90, 255];
        run(&mut s, "image.mode.grayscale", json!({"method": method}));
        assert_eq!(s.doc.layers[0].pixels.data, [0, 0, 0, 255, 90, 90, 90, 255], "{method}");
        assert_eq!((mode_of(&s), s.color_mode), (Mode::Gray, ColorMode::Gray));
    }
}

#[test]
fn indexed_documents_use_only_the_colors_of_the_table() {
    for palette in ["adaptive", "web", "uniform"] {
        for dither in ["none", "diffusion", "pattern", "noise"] {
            let mut s = StudioSession::new_showcase_doc();
            run(&mut s, "image.mode.indexed", json!({"palette": palette, "colors": 64, "dither": dither}));
            let table = palette_of(&s);
            assert!(!table.is_empty() && table.len() <= 256, "{palette} {dither}");
            for l in s.doc.layers.iter().filter(|l| l.has_pixels) {
                assert!(l.pixels.data.chunks_exact(4).all(|p| p[3] == 0 || table.contains(&[p[0], p[1], p[2]])), "{palette} {dither} {}", l.id);
            }
        }
    }
    let mut s = deep(BitDepth::U8);
    let e = fails(&mut s, "image.mode.indexed", json!({"palette": "exact"}));
    assert!(e.contains("256"), "{e}");
    fails(&mut s, "image.mode.indexed", json!({"palette": "none"}));
    fails(&mut s, "image.mode.indexed", json!({"palette": "custom"}));
    run(&mut s, "image.mode.indexed", json!({"palette": "custom", "customColors": ["#000000", "#ffffff", [200, 30, 40]], "dither": "none"}));
    assert!(palette_of(&s).contains(&[200, 30, 40]));
    // A changed color in the table changes the pixels.
    run(&mut s, "image.mode.colorTable", json!({"index": 1, "color": "#336699"}));
    assert!(s.doc.layers[0].pixels.data.chunks_exact(4).all(|p| p[..3] != [255, 255, 255]));
    fails(&mut s, "image.mode.16BitsPerChannel", json!({}));
}

#[test]
fn a_duotone_keeps_its_tones_as_a_multichannel_document() {
    for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
        let mut s = deep(depth);
        run(&mut s, "image.mode.grayscale", json!({}));
        let before = s.doc.layers[0].pixels.clone_surface();
        // A black ink with a straight curve does not change the gray image.
        run(&mut s, "image.mode.duotone", json!({"type": "monotone", "ink1": "#000000"}));
        run(&mut s, "image.mode.multichannel", json!({}));
        assert_eq!((mode_of(&s), space_of(&s)), (Mode::Multichannel, Space::Gray));
        for (i, (a, b)) in before.data.iter().zip(&s.doc.layers[0].pixels.data).enumerate() {
            assert!(a.abs_diff(*b) <= 1, "{depth:?} value {i}: {a} {b}");
        }
    }
}

#[test]
fn bitmap_duotone_and_multichannel_work_from_each_mode() {
    for method in ["threshold", "pattern", "diffusion", "halftone"] {
        let mut s = deep(BitDepth::U16);
        run(&mut s, "image.mode.bitmap", json!({"method": method, "frequency": 20, "angle": 30, "shape": "diamond"}));
        assert_eq!(badge(&s), "Bitmap/1");
        assert!(s.doc.layers[0].pixels.data.chunks_exact(4).all(|p| p == [0, 0, 0, 255] || p == [255; 4]), "{method}");
    }
    let mut s = deep(BitDepth::U8);
    fails(&mut s, "image.mode.bitmap", json!({"method": "stripes"}));
    fails(&mut s, "image.mode.bitmap", json!({"frequency": -4}));
    run(&mut s, "image.mode.duotone", json!({"type": "duotone", "ink1": "#000000", "ink2": "#c04000"}));
    assert_eq!((mode_of(&s), inks_of(&s).len(), s.color_mode), (Mode::Duotone, 2, ColorMode::Gray));
    let colors: Vec<[u8; 3]> = s.doc.layers[0].pixels.data.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect();
    assert!(colors.iter().any(|c| c[0] > c[2] + 10), "the second ink gives a color");
    for start in ["image.mode.rgb", "image.mode.cmyk", "image.mode.lab", "image.mode.grayscale"] {
        let mut s = deep(BitDepth::U16);
        run(&mut s, start, json!({}));
        run(&mut s, "image.mode.multichannel", json!({}));
        assert_eq!(mode_of(&s), Mode::Multichannel, "{start}");
        assert_eq!(channel_names(&s).len(), resolve_native(&s, 1).unwrap().stride() - 1);
        run(&mut s, "image.mode.rgb", json!({}));
        assert_eq!(badge(&s), "RGB/16");
    }
}

#[test]
fn toning_brings_bright_values_into_range() {
    let make = || {
        let mut s = StudioSession::new_blank("t", 64, 64, Rgba8::white());
        run(&mut s, "image.mode.32BitsPerChannel", json!({}));
        let v = (0..64 * 64).flat_map(|i| [i as f32 / 200.0, i as f32 / 400.0, 0.5, 1.0]).collect();
        store(&mut s, 1, DeepBuffer::new(64, 64, v).unwrap()).unwrap();
        s
    };
    for method in ["exposure", "highlight", "equalize", "local"] {
        let mut s = make();
        run(&mut s, "image.mode.16BitsPerChannel", json!({"method": method}));
        assert_eq!(badge(&s), "RGB/16");
        let v = pixels(&s);
        assert!(v.iter().all(|v| (0.0..=1.0).contains(v)), "{method}");
        if method != "exposure" {
            // These methods keep differences between values above white.
            assert!(levels(&v, 0) > 300, "{method}: {}", levels(&v, 0));
        }
        let mut s = make();
        run(&mut s, "image.mode.hdrToning", json!({"method": method, "exposure": -1.0}));
        assert_eq!(badge(&s), "RGB/32F");
    }
    fails(&mut make(), "image.mode.16BitsPerChannel", json!({"method": "magic"}));
}

#[test]
fn edits_respect_locks_selections_and_wrong_parameters() {
    let ids = [
        "image.deep.brightnessContrast",
        "image.deep.levels",
        "image.deep.curves",
        "image.deep.exposure",
        "filter.deep.gaussianBlur",
        "filter.deep.boxBlur",
        "filter.deep.unsharpMask",
        "filter.deep.addNoise",
        "edit.deep.gradientFill",
        "layer.deep.resize",
        "layer.deep.rotate",
    ];
    for id in ids {
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            run(&mut deep(depth), id, json!({}));
        }
        let mut s = deep(BitDepth::U16);
        s.doc.layers[0].flags.locked_all = true;
        assert_eq!(fails(&mut s, id, json!({})), "The active layer is locked");
    }
    let mut s = deep(BitDepth::U16);
    for (id, p) in [
        ("image.deep.levels", json!({"inBlack": 200, "inWhite": 100})),
        ("image.deep.levels", json!({"channel": "alpha"})),
        ("image.deep.curves", json!({"points": [[0, 0]]})),
        ("image.deep.curves", json!({"points": [[0, 0], [0, 9]]})),
        ("image.deep.exposure", json!({"exposure": "high"})),
        ("filter.deep.gaussianBlur", json!({"radius": 5000})),
        ("filter.deep.addNoise", json!({"distribution": "pink"})),
        ("edit.deep.gradientFill", json!({"start": [0, 0]})),
        ("edit.deep.gradientFill", json!({"start": [4, 4], "end": [4, 4]})),
        ("edit.deep.gradientFill", json!({"stops": [{"pos": 0}]})),
        ("layer.deep.resize", json!({"width": 20000})),
        ("layer.deep.rotate", json!({"filter": "magic"})),
    ] {
        fails(&mut s, id, p);
    }
    // Only the selected half changes, and the other half keeps each bit.
    let before = pixels(&s);
    s.doc.selection = Mask8 { w: W, h: H, data: (0..W * H).map(|i| if i % W < W / 2 { 255 } else { 0 }).collect() };
    s.doc.has_selection = true;
    let r = run(&mut s, "image.deep.brightnessContrast", json!({"brightness": 20}));
    assert_eq!(r["changedPixels"], json!(W * H / 2));
    for (i, (a, b)) in before.chunks_exact(4).zip(pixels(&s).chunks_exact(4)).enumerate() {
        assert_eq!(a == b, i as u32 % W >= W / 2, "pixel {i}");
    }
}

#[test]
fn neutral_edits_change_nothing() {
    for depth in [BitDepth::U16, BitDepth::F32] {
        let mut s = deep(depth);
        let before = pixels(&s);
        for (id, p) in [
            ("image.deep.brightnessContrast", json!({})),
            ("image.deep.curves", json!({})),
            ("image.deep.exposure", json!({})),
            ("filter.deep.addNoise", json!({"amount": 0})),
            ("layer.deep.rotate", json!({"angle": 360})),
            ("layer.deep.resize", json!({})),
        ] {
            run(&mut s, id, p);
            let error = pixels(&s).iter().zip(&before).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(error < 1e-6, "{id} {depth:?}: {error}");
        }
    }
}

#[test]
fn resize_and_rotate_keep_the_center() {
    let mut s = deep(BitDepth::U16);
    let r = run(&mut s, "layer.deep.resize", json!({"width": 256}));
    assert_eq!((r["w"].clone(), r["h"].clone(), r["x"].clone(), r["y"].clone()), (json!(256), json!(8), json!(128), json!(4)));
    let r = run(&mut s, "layer.deep.rotate", json!({"angle": 90}));
    assert_eq!((r["w"].clone(), r["h"].clone(), r["x"].clone(), r["y"].clone()), (json!(8), json!(256), json!(252), json!(-120)));
    // Four quarter turns restore the image.
    let mut s = deep(BitDepth::U16);
    let before = pixels(&s);
    (0..4).for_each(|_| drop(run(&mut s, "layer.deep.rotate", json!({"angle": 90}))));
    assert!(pixels(&s) == before);
}

#[test]
fn statistics_give_the_known_values() {
    let mut s = StudioSession::new_blank("t", 4, 1, Rgba8::white());
    s.doc.layers[0].pixels.data = vec![0, 10, 255, 255, 0, 20, 255, 255, 255, 30, 255, 255, 51, 40, 0, 255];
    let r = info::statistics(&s, Some(1), 256).unwrap();
    assert_eq!((r.pixels, r.channels.len()), (4, 4));
    let red = &r.channels[0];
    assert_eq!((red.min, red.max, red.median, red.clipped_low, red.clipped_high), (0.0, 1.0, 0.0, 50.0, 25.0));
    assert!((red.mean - 0.3).abs() < 1e-6 && (red.std_dev - 0.4123).abs() < 1e-3, "{red:?}");
    assert_eq!((red.histogram[0], red.histogram[51], red.histogram[255], red.histogram.iter().sum::<u64>()), (2, 1, 1, 4));
    let n = info::statistics(&deep(BitDepth::U16), None, 65536).unwrap();
    assert_eq!(n.channels[0].histogram.iter().filter(|v| **v > 0).count(), W as usize);
    assert!(info::statistics(&s, None, 100).is_err() && info::statistics(&s, Some(9), 256).is_err());
    let c = info::sample_color(&s, Some(1), info::Sampler { x: 2, y: 0, size: 1 }).unwrap().unwrap();
    assert_eq!((c.rgb[0], c.hsb[2], c.alpha), (1.0, 100.0, 1.0));
    assert!((c.hsb[0] - 300.0).abs() < 1.0);
    run(&mut s, "image.deep.addSampler", json!({"x": 1, "y": 0, "size": 3}));
    assert_eq!(run(&mut s, "image.deep.clearSamplers", json!({}))["removed"], json!(1));
    fails(&mut s, "image.deep.sampleColor", json!({"x": 90}));
}

#[test]
fn project_chunks_restore_all_modes() {
    let setups: [(&str, Value); 7] = [
        ("image.mode.rgb", json!({})),
        ("image.mode.cmyk", json!({})),
        ("image.mode.lab", json!({})),
        ("image.mode.grayscale", json!({})),
        ("image.mode.duotone", json!({"type": "tritone"})),
        ("image.mode.multichannel", json!({})),
        ("image.mode.indexed", json!({"palette": "uniform"})),
    ];
    for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
        for (id, p) in &setups {
            if *id == "image.mode.indexed" && depth != BitDepth::U8 {
                continue;
            }
            let mut s = deep(depth);
            run(&mut s, id, p.clone());
            sync(&mut s).unwrap();
            let chunks = s.v5.deep.save_chunks();
            let mut t = StudioSession::new_blank("t", W, H, Rgba8::white());
            t.doc = s.doc.clone();
            t.v5.deep.load_chunks(&chunks).unwrap();
            Module.after_open(&mut t, "x", &[]);
            assert_eq!((badge(&t), palette_of(&t)), (badge(&s), palette_of(&s)), "{id} {depth:?}");
            assert_eq!(resolve_native(&t, 1), resolve_native(&s, 1), "{id} {depth:?}");
            assert_eq!(resolve(&t, 1).map(|d| d.rgba), resolve(&s, 1).map(|d| d.rgba), "{id} {depth:?}");
            // Damaged chunks give an error or a valid state, and no panic.
            for i in 0..chunks.len() {
                for cut in [0, 1, 5, 12, chunks[i].data.len() / 2] {
                    let mut bad = chunks.clone();
                    bad[i].data.truncate(cut);
                    let _ = State::default().load_chunks(&bad);
                }
            }
        }
    }
}

#[test]
fn each_command_has_a_unique_id_and_runs_without_parameters() {
    let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).collect();
    assert!(ids.iter().all(|i| !i.is_empty()));
    ids.sort_unstable();
    ids.windows(2).for_each(|w| assert_ne!(w[0], w[1]));
    for id in ids.iter().chain(mode::OVERRIDES) {
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            // A command can refuse a mode, but the message must be useful.
            if let Err(e) = deep(depth).dispatch(id, &json!({})) {
                assert!(e.len() > 10 && !e.contains("Unknown command"), "{id}: {e}");
            }
        }
    }
    let s = deep(BitDepth::U16);
    let none = json!({});
    assert!(s.encode_document(&SaveRequest { ext: "exr", quality: 90, scale_pct: 100, params: &none }).is_ok());
}
