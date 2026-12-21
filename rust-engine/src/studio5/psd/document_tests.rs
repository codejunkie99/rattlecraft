//! Tests of open and save with complete documents.

use std::sync::Arc;

use serde_json::json;

use super::bytes::Blob;
use super::export::{Options, decide_version, export};
use super::model::{File, LayerRecord, Version};
use super::tests::{FILES, Random, damage, file};
use super::{Module, import};
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{AdjustmentParams, Layer, LayerKind};
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::compositor::options::{BlendOptions, Knockout, MaskOptions};
use crate::studio5::layout::artboards::{Artboard, Background};
use crate::studio5::layout::geom::IRect;
use crate::studio5::vector::add_shape_layer;
use crate::studio5::vector::layer::{Paint, ShapeLayer, ShapeStroke};
use crate::studio5::vector::shapes::Shape;
use crate::studio5::vector::stroke::StrokeStyle;
use crate::studio5::{Area, AreaState};

fn open(name: &str) -> StudioSession {
    let mut s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
    s.open_bytes(name, &file(name), None).unwrap_or_else(|e| panic!("{name}: {e}"));
    s
}

fn save(s: &StudioSession) -> File {
    File::parse(&Blob::new(export(s, &Options::default()).unwrap().bytes)).unwrap()
}

fn reopen(s: &StudioSession) -> StudioSession {
    let mut out = StudioSession::new_blank("t", 4, 4, Rgba8::white());
    out.open_bytes("new.psd", &export(s, &Options::default()).unwrap().bytes, None).unwrap();
    out
}

fn index(s: &StudioSession, name: &str) -> usize {
    s.doc.layers.iter().position(|l| l.name == name.as_bytes()).unwrap_or_else(|| panic!("no layer {name}"))
}

#[test]
fn an_unchanged_document_gives_the_same_bytes() {
    for (name, data) in FILES {
        let s = open(name);
        let out = export(&s, &Options::default()).unwrap();
        assert!(out.identical && out.bytes == *data, "{name}");
    }
}

#[test]
fn a_file_with_groups_masks_and_effects_becomes_a_document() {
    let s = open("layers.psd");
    let layer = |name: &str| &s.doc.layers[index(&s, name)];
    assert_eq!((s.doc.w, s.doc.h, s.doc.ppi, s.doc.layers.len()), (24, 18, 300, 11));
    let child = layer("Child, Übung 😀");
    assert_eq!((child.opacity, child.fill_opacity, child.flags.color_label), (200, 128, 3));
    assert_eq!((child.offset_x, child.offset_y, child.pixels.w, child.pixels.h), (2, 1, 12, 10));
    assert!(child.has_mask && child.flags.alpha_lock);
    let group = layer("Group 1");
    assert_eq!((group.kind, group.blend), (LayerKind::Group, BlendMode::PassThrough));
    assert_eq!(child.parent_id, group.id);
    assert!(group.flags.locked_all);
    let clipped = layer("Clipped");
    assert_eq!((clipped.blend, clipped.flags.clipped, clipped.flags.visible), (BlendMode::Multiply, true, false));
    assert!(s.v5.compositor.styles.contains_key(&clipped.id));
    assert_eq!(layer("Color Fill 1").kind, LayerKind::Fill);
    let text = layer("Hi, Größe");
    assert_eq!((text.kind, s.v5.psd.text[&text.id].trim_end()), (LayerKind::Text, "Hi, Größe\nrow 2"));
    assert_eq!(s.doc.guides.iter().filter(|g| g.horizontal).count(), 1);
    assert_eq!(s.alpha_channels[0].name, "Alpha 1 ß");
    assert!(s.v5.color.document_profile.is_some());
    let s = open("adjust.psd");
    assert_eq!(s.doc.layers.iter().filter(|l| l.kind == LayerKind::Adjustment).count(), 16);
}

#[test]
fn options_masks_light_and_comps_go_into_the_file_and_back() {
    const CHILD: &str = "Child, Übung 😀";
    let id = |s: &StudioSession, name: &str| s.doc.layers[index(s, name)].id;
    let mut s = open("layers.psd");
    let (child, clipped) = (id(&s, CHILD), id(&s, "Clipped"));
    let light = s.v5.compositor.global_light;
    assert_eq!((light.angle_deg, light.altitude_deg), (77.0, 33.0));
    assert_eq!(s.v5.compositor.options[&child].knockout, Knockout::Shallow);
    let comp = &s.v5.automate.comps.list[0];
    assert_eq!((comp.id, comp.name.as_str(), comp.layers.len()), (77, "Comp A", s.doc.layers.len()));

    let before = s.v5.clone();
    let options = BlendOptions { knockout: Knockout::Deep, channels: [true, false, true], vector_mask_hides_effects: true, ..Default::default() };
    s.v5.compositor.options.insert(clipped, options);
    let mask = MaskOptions { density: 0.4, feather: 2.5, linked: false, ..Default::default() };
    s.v5.compositor.masks.insert(child, mask);
    s.v5.compositor.global_light.angle_deg = -45.0;
    let comp = &mut Arc::make_mut(&mut s.v5.automate.comps).list[0];
    comp.position = true;
    let state = comp.layers.get_mut(&child).unwrap();
    state.x += 7;
    let x = state.x;

    let new = reopen(&s);
    let o = &new.v5.compositor.options[&id(&new, "Clipped")];
    assert_eq!((o.knockout, o.channels, o.vector_mask_hides_effects), (Knockout::Deep, [true, false, true], true));
    let m = new.v5.compositor.masks[&id(&new, CHILD)];
    assert!((m.density - 0.4).abs() < 0.003 && m.feather == 2.5 && !m.linked, "{m:?}");
    assert_eq!(new.v5.compositor.global_light.angle_deg, -45.0);
    let comp = &new.v5.automate.comps.list[0];
    assert!(comp.position && comp.layers[&id(&new, CHILD)].x == x);

    // The first state gives the original bytes again.
    s.v5 = before;
    assert!(export(&s, &Options::default()).unwrap().identical);
}

#[test]
fn a_change_of_one_layer_keeps_all_other_parts() {
    let before = File::parse(&Blob::from(file("layers.psd"))).unwrap();
    let mut s = open("layers.psd");
    let i = index(&s, "Clipped");
    s.doc.layers[i].opacity = 77;
    let i = index(&s, "Child, Übung 😀");
    s.doc.layers[i].pixels.data[..4].copy_from_slice(&[1, 2, 3, 255]);
    let after = save(&s);
    assert_eq!(after.records().len(), before.records().len());
    for (a, b) in before.records().iter().zip(after.records()) {
        match import::name(a).as_str() {
            "Clipped" => assert_eq!(*b, LayerRecord { opacity: 77, ..a.clone() }),
            "Child, Übung 😀" => {
                // The pixels are new. The mask and all blocks have the same bytes.
                assert_eq!((&a.blocks, &a.mask, a.rect), (&b.blocks, &b.mask, b.rect));
                assert_eq!(a.channel(-2), b.channel(-2));
            }
            _ => assert_eq!(a, b),
        }
    }
    assert_eq!(before.layers.blocks, after.layers.blocks);
    for r in before.resources.items.iter().filter(|r| ![1036, 1057, 1033].contains(&r.id)) {
        assert!(after.resources.items.contains(r), "resource {}", r.id);
    }
    let r = reopen(&s);
    assert_eq!(r.doc.layers[i].pixels.data, s.doc.layers[i].pixels.data);
}

#[test]
fn an_adjustment_change_writes_only_its_block() {
    let mut s = open("adjust.psd");
    let i = s.doc.layers.iter().position(|l| matches!(l.adjustment, AdjustmentParams::Threshold { .. })).unwrap();
    s.doc.layers[i].adjustment = AdjustmentParams::Threshold { level: 200 };
    let name = String::from_utf8(s.doc.layers[i].name.clone()).unwrap();
    let before = File::parse(&Blob::from(file("adjust.psd"))).unwrap();
    let after = save(&s);
    for (a, b) in before.records().iter().zip(after.records()) {
        assert_eq!(a == b, import::name(a) != name);
    }
    assert_eq!(reopen(&s).doc.layers[i].adjustment, AdjustmentParams::Threshold { level: 200 });
}

#[test]
fn a_new_document_with_a_group_and_a_mask_opens_again() {
    let mut s = StudioSession::new_blank("t", 9, 7, Rgba8::new(10, 20, 30, 255));
    let mut group = Layer::new_raster(5, "Größe 1".as_bytes(), 1, 1, Rgba8::transparent());
    (group.kind, group.has_pixels, group.blend) = (LayerKind::Group, false, BlendMode::PassThrough);
    let mut l = Layer::new_raster(4, b"In", 3, 2, Rgba8::new(200, 100, 50, 128));
    (l.parent_id, l.offset_x, l.offset_y, l.blend, l.opacity) = (5, 2, 3, BlendMode::Screen, 90);
    (l.has_mask, l.mask) = (true, Mask8::new(9, 7, 0));
    l.mask.data[3 * 9 + 2] = 99;
    let a = Layer::new_adjustment(6, b"Posterize", AdjustmentParams::Posterize { levels: 5 });
    s.doc.layers.extend([l, group, a]);
    s.doc.next_layer_id = 7;
    for version in [Version::Psd, Version::Psb] {
        let out = export(&s, &Options { version: Some(version), ..Default::default() }).unwrap();
        assert_eq!((out.layers, out.groups, out.identical), (3, 1, false));
        let mut r = StudioSession::new_blank("t", 1, 1, Rgba8::white());
        r.open_bytes("a", &out.bytes, None).unwrap();
        assert_eq!(r.doc.layers.len(), 4);
        for (a, b) in s.doc.layers.iter().zip(&r.doc.layers) {
            assert_eq!((&a.name, a.id, a.parent_id, a.kind), (&b.name, b.id, b.parent_id, b.kind));
            assert_eq!((a.blend, a.opacity, a.adjustment), (b.blend, b.opacity, b.adjustment));
            assert_eq!(a.has_mask, b.has_mask);
            if a.has_mask {
                assert_eq!(a.mask.data, b.mask.data);
            }
            if a.has_pixels {
                assert_eq!((a.offset_x, a.offset_y, &a.pixels.data), (b.offset_x, b.offset_y, &b.pixels.data));
            }
        }
        assert_eq!(r.composite_output().data, s.composite_output().data);
    }
}

#[test]
fn pixels_without_a_change_keep_their_samples() {
    for name in ["cmyk.psd", "gray.psd", "lab.psb", "deep16.psd", "deep16.psb", "deep32.psd"] {
        let before = File::parse(&Blob::from(file(name))).unwrap();
        let mut s = open(name);
        s.doc.layers[1].pixels.data[..4].copy_from_slice(&[128, 128, 128, 255]);
        let after = save(&s);
        let planes = |f: &File| import::decode_planes(f, &f.records()[1]).unwrap();
        let ((a, a_alpha), (b, b_alpha)) = (planes(&before), planes(&after));
        let size = before.header.depth as usize / 8;
        for (a, b) in a.iter().chain([&a_alpha]).zip(b.iter().chain([&b_alpha])) {
            assert_eq!(a.as_ref().map(|p| &p[size..]), b.as_ref().map(|p| &p[size..]), "{name}");
        }
        assert_eq!(before.records()[0], after.records()[0], "{name}");
        assert_eq!(before.header.mode, after.header.mode);
    }
}

#[test]
fn the_project_keeps_the_original_file() {
    let s = open("layers.psd");
    let chunks = s.v5.psd.save_chunks();
    let mut state = super::State::default();
    state.load_chunks(&chunks).unwrap();
    assert!(state.source.unwrap().bytes[..] == file("layers.psd")[..]);
    assert_eq!(state.text, s.v5.psd.text);
    let mut bad = super::State::default();
    bad.load_chunks(&[crate::studio5::Chunk::new("source.psd", vec![1, 2, 3])]).unwrap();
    assert!(bad.source.is_none() && bad.warnings.len() == 1);
}

#[test]
fn commands_have_results_and_reject_bad_values() {
    let mut s = open("layers.psd");
    let v = Module.dispatch(&mut s, "file.psdVerify", &json!({})).unwrap();
    assert_eq!((&v["identical"], &v["opens"]), (&json!(true), &json!(true)));
    let v = Module.dispatch(&mut s, "file.psdInfo", &json!({})).unwrap();
    assert_eq!((&v["width"], v["layers"].as_array().unwrap().len()), (&json!(24), 12));
    assert!(Module.dispatch(&mut s, "file.export.exportPsd", &json!({"format": "gif"})).is_err());
    assert!(Module.dispatch(&mut s, "file.openPsdMerged", &json!({})).is_err());
    assert_eq!(s.doc.layers.len(), 11);
    assert_eq!(decide_version(30_000, 30_000, 1 << 30), Version::Psd);
    assert_eq!(decide_version(30_001, 1, 0), Version::Psb);
    assert_eq!(decide_version(1, 1, 1 << 31), Version::Psb);
}

#[test]
fn damaged_files_give_an_error_or_a_document() {
    let mut rng = Random(5);
    for (_, data) in FILES {
        let run = |bytes: Vec<u8>| {
            if let Ok(f) = File::parse(&Blob::new(bytes)) {
                let _ = import::import(&f, false);
                let _ = import::import(&f, true);
            }
        };
        for n in (0..data.len()).step_by(if data.len() < 3000 { 5 } else { 97 }) {
            run(data[..n].to_vec());
        }
        for _ in 0..150 {
            // A side of up to 16,384 pixels is valid, so keep the size of the image.
            let mut bad = damage(data, &mut rng);
            if bad.len() > 26 {
                bad[14..22].copy_from_slice(&data[14..22]);
            }
            run(bad);
        }
    }
}

#[test]
fn artboards_and_shapes_go_into_the_file_and_back() {
    let mut s = open("layers.psd");
    let group = s.doc.layers.iter().find(|l| l.kind == LayerKind::Group).unwrap();
    let anchor = (group.offset_x, group.offset_y);
    let board = Artboard { layer_id: group.id, rect: IRect::new(4, 5, 60, 40), anchor, background: Background::Black, preset: String::new() };
    s.v5.layout.content.artboards.push(board.clone());
    let stroke = ShapeStroke { style: StrokeStyle { width: 3.0, ..Default::default() }, paint: Paint::solid([0, 0, 255, 255]) };
    let shape = Shape::Ellipse { x: 8.0, y: 8.0, w: 30.0, h: 20.0 };
    let shape = ShapeLayer::new(shape, Paint::solid([255, 0, 0, 255]), Some(stroke));
    let id = add_shape_layer(&mut s, "Ellipse", shape).unwrap();
    let back = reopen(&s);
    assert_eq!(back.v5.layout.content.artboards, [board]);
    let (a, b) = (&s.v5.vector.shapes[&id], &back.v5.vector.shapes[&id]);
    assert_eq!((&a.items, &a.fill, &a.stroke), (&b.items, &b.fill, &b.stroke));
}
