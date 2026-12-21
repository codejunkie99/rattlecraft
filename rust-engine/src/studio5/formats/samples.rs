//! Sample files for the checks with other programs. Both tests are ignored, because they need
//! a directory with the environment variable `RC_SAMPLES`. The page `docs/studio5/formats.md`
//! gives the results of these checks.

use std::path::PathBuf;

use serde_json::json;

use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;

fn dir(sub: &str) -> PathBuf {
    PathBuf::from(std::env::var("RC_SAMPLES").expect("set RC_SAMPLES to a directory")).join(sub)
}

/// A picture with gradients, sharp edges and all alpha values.
pub fn test_picture(w: u32, h: u32) -> Surface {
    let mut s = Surface::blank(w, h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x * 255 / w.max(2), y * 255 / h.max(2));
            let ring = ((x as i32 - w as i32 / 2).pow(2) + (y as i32 - h as i32 / 2).pow(2)) / 40 % 2 == 0;
            let a = if y < h / 4 { u } else { 255 };
            s.set_pixel(x, y, Rgba8::new(u as u8, v as u8, if ring { 220 } else { 30 }, a as u8));
        }
    }
    s
}

/// A document with nested groups, masks, blend modes, clipping and special names.
pub fn test_document() -> StudioSession {
    let mut s = StudioSession::new_blank("sample", 200, 120, Rgba8::new(240, 235, 225, 255));
    s.doc.ppi = 150;
    let mut add = |name: &str, parent: u32, f: &dyn Fn(&mut Layer)| {
        let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
        l.pixels = test_picture(90, 60);
        f(&mut l);
        let i = s.doc.add_layer(l);
        s.doc.layers[i].parent_id = parent;
        s.doc.layers[i].id
    };
    add("Offset & <name> \"q\" 'a'", 0, &|l| (l.offset_x, l.offset_y) = (-20, 30));
    add("Multiply 😀", 0, &|l| {
        l.blend = BlendMode::Multiply;
        l.opacity = 128;
        (l.offset_x, l.offset_y) = (60, 10);
    });
    // The group layer comes after its children, so it gets id 7.
    let group = 7;
    add("base", group, &|l| (l.offset_x, l.offset_y) = (90, 50));
    add("clipped", group, &|l| {
        l.flags.clipped = true;
        l.pixels = Surface::new(200, 40, Rgba8::new(255, 80, 0, 200));
        l.offset_y = 70;
    });
    add("masked", group, &|l| {
        l.has_mask = true;
        l.mask = Mask8::new(200, 120, 0);
        (0..60).for_each(|y| (0..90).for_each(|x| l.mask.set(x, y, (x * 2) as u8)));
    });
    let id = add("Group", 0, &|l| {
        l.kind = LayerKind::Group;
        l.has_pixels = false;
        l.opacity = 230;
        l.has_mask = true;
        l.mask = Mask8::new(200, 120, 255);
        (0..30).for_each(|y| (0..200).for_each(|x| l.mask.set(x, y, 90)));
    });
    assert_eq!(id, group);
    s
}

#[test]
#[ignore = "writes files for checks with other programs"]
fn write_samples() {
    let out = dir("out");
    std::fs::create_dir_all(&out).unwrap();
    let mut s = test_document();
    let r = s.dispatch("file.export.exportOra", &json!({"path": out.join("sample.ora").to_str().unwrap()})).unwrap();
    println!("{r}");
    // The picture that the layer tree gives, from the small compositor in the tests.
    let mut expected = Surface::blank(s.doc.w, s.doc.h);
    for (d, p) in expected.data.chunks_exact_mut(4).zip(super::ora::tests::render(&s.doc)) {
        let a = p[3].max(1e-6);
        d.copy_from_slice(&[p[0] / a, p[1] / a, p[2] / a, p[3]].map(|v| (v * 255.0 + 0.5) as u8));
    }
    let png = super::png::encode_surface(&expected, super::png::Effort::Normal, Vec::new()).unwrap();
    std::fs::write(out.join("sample.ora.expected.png"), png).unwrap();
}
