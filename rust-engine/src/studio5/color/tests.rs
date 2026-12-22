//! Tests that use complete profiles, files or a complete session.

use std::sync::Arc;

use serde_json::{Value, json};

use super::builtin::{self, Loaded};
use super::curve::Curve;
use super::icc::{Class, Intent, Profile, Space, md5, profile_id};
use super::ink::{BlackGeneration, Model, Press};
use super::spaces::*;
use super::transform::{Step, Transform, between, from_lab, link, round_trip, to_lab};
use super::writer::{Version, Writer};
use super::*;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::FillSpec;
use crate::rt_core::doc::Layer;
use crate::studio_pro3::ColorProfile;
use crate::studio5::AreaState;
use crate::studio5::compositor::style::{Contour, EffectFill, LayerStyle, Shadow};
use crate::studio5::deep::DeepBuffer;

const REL: Intent = Intent::RelativeColorimetric;

fn builtin_profile(i: usize) -> &'static Profile {
    &builtin::get(i).profile
}

fn session(w: u32, h: u32, c: [u8; 3]) -> StudioSession {
    StudioSession::new_blank("test", w, h, Rgba8::new(c[0], c[1], c[2], 255))
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Result<Value, String> {
    s.dispatch(id, &p)
}

/// RGB colors in an even grid.
fn cube(n: usize) -> impl Iterator<Item = Vec3> {
    let k = (n - 1) as f64;
    (0..n * n * n).map(move |i| [(i / (n * n)) as f64 / k, (i / n % n) as f64 / k, (i % n) as f64 / k])
}

#[track_caller]
fn near(a: Vec3, b: Vec3, tolerance: f64) {
    assert!((0..3).all(|i| (a[i] - b[i]).abs() <= tolerance), "{a:?} is not {b:?}");
}

#[test]
fn md5_gives_the_values_of_rfc_1321() {
    let hex = |b: [u8; 16]| b.iter().map(|v| format!("{v:02x}")).collect::<String>();
    assert_eq!(hex(md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(hex(md5(b"message digest")), "f96b697d7cb7938d525a2f31aaf161d0");
    let long = b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
    assert_eq!(hex(md5(long)), "57edf4a22be3c955ac49da2e2107b67a");
}

#[test]
fn each_built_in_profile_reads_back_in_both_versions() {
    for i in 0..builtin::NAMES.len() {
        for v in [Version::V2, Version::V4] {
            let bytes = builtin::build(i, v).unwrap();
            assert_eq!(bytes.len() % 4, 0);
            assert_eq!(builtin::build(i, v).unwrap(), bytes, "the same input gives the same bytes");
            let p = Profile::parse(&bytes).unwrap();
            assert!(p.can_read() && p.can_write(), "{}", p.description);
            assert_eq!(p.version.0, if v == Version::V4 && i != builtin::COATED { 4 } else { 2 });
            if p.version.0 == 4 {
                assert_eq!(bytes[84..100], profile_id(&bytes), "the file holds its own identity");
            }
            // White of the device is white of the connection space.
            let white = match p.space {
                Space::Lab => vec![100.0, 0.0, 0.0],
                Space::Cmyk => vec![0.0; 4],
                s => vec![1.0; s.channels()],
            };
            let lab = to_lab(&p, REL).unwrap().eval(&white);
            near([lab[0], lab[1], lab[2]], [100.0, 0.0, 0.0], 0.01);
        }
    }
    assert_eq!(builtin_profile(builtin::SRGB).description, "sRGB (RattleCraft)");
    assert_eq!(builtin_profile(builtin::COATED).class, Class::Output);
}

#[test]
fn srgb_agrees_with_the_direct_formulas_and_all_round_trips_are_exact() {
    let lab = to_lab(builtin_profile(builtin::SRGB), REL).unwrap();
    for c in cube(6) {
        // The numbers in the file have 16 fraction bits.
        near(lab.eval3(c), srgb_to_lab(c), 0.02);
    }
    for i in [0, 1, 2, 3, 4, 5, 6] {
        let p = builtin_profile(i);
        let (a, b) = (to_lab(p, REL).unwrap(), from_lab(p, REL).unwrap());
        for c in cube(6) {
            near(b.eval3(a.eval3(c)), c, 1e-6);
        }
    }
}

#[test]
fn known_colors_convert_to_the_published_values() {
    // sRGB red in Display P3 is 0.9175, 0.2003, 0.1386 (CSS Color 4). sRGB green in Adobe RGB
    // is 144, 255, 60.
    let t = between(builtin_profile(builtin::SRGB), builtin_profile(builtin::DISPLAY_P3), REL, true).unwrap();
    near(t.eval3([1.0, 0.0, 0.0]), [0.9175, 0.2003, 0.1386], 4e-4);
    let t = between(builtin_profile(builtin::SRGB), builtin_profile(builtin::ADOBE_RGB), REL, true).unwrap();
    assert_eq!(to_u8(t.eval3([0.0, 1.0, 0.0])), [144, 255, 60]);
    // Equal values stay neutral in each RGB space.
    for v in 0..=20 {
        let c = t.eval3([v as f64 / 20.0; 3]);
        assert!((c[0] - c[1]).abs() < 1e-4 && (c[1] - c[2]).abs() < 1e-4, "{c:?}");
    }
}

/// All built-in RGB pairs: the fast path for 8 bits gives the exact rounded value.
#[test]
fn the_fast_path_for_8_bits_is_equal_to_the_direct_calculation() {
    let colors: Vec<u8> = (0..30_000u32).flat_map(|i| [(i * 7) as u8, (i * 31 >> 3) as u8, (i * 113 >> 5) as u8, i as u8]).collect();
    for (a, b) in [(0, 1), (1, 0), (2, 0), (0, 3), (3, 0), (4, 5), (6, 0), (0, 6), (0, 7), (7, 0), (8, 2)] {
        let t = between(builtin_profile(a), builtin_profile(b), REL, true).unwrap();
        let mut fast = colors.clone();
        t.rgba8(&mut fast, false).unwrap();
        for (f, c) in fast.chunks_exact(4).zip(colors.chunks_exact(4)) {
            let gray = builtin_profile(a).space == Space::Gray;
            let input = if gray { from_u8([super::transform::tests_gray(c); 3]) } else { from_u8([c[0], c[1], c[2]]) };
            let exact = t.rgb(input);
            let want = to_u8(exact);
            assert!((0..3).all(|k| f[k].abs_diff(want[k]) <= 1) && f[3] == c[3], "{a} to {b}: {c:?} {f:?} {want:?}");
            // Only a value at the limit between two codes can differ, because of 32-bit sums. For example, the
            // linear code 129 is 188.49999985 in sRGB.
            for k in (0..3).filter(|k| f[*k] != want[*k]) {
                let part = (exact[k] * 255.0).rem_euclid(1.0);
                assert!((part - 0.5).abs() < 0.005, "{a} to {b}: {c:?} {f:?} {exact:?}");
            }
        }
    }
}

#[test]
fn the_grid_for_table_profiles_has_a_mean_error_below_one_step() {
    let press = builtin_profile(builtin::COATED);
    let colors: Vec<u8> = (0..24_000u32).flat_map(|i| [(i * 7) as u8, (i * 31 >> 3) as u8, (i * 113 >> 5) as u8, 255]).collect();
    let t = between(builtin_profile(builtin::SRGB), press, REL, true).unwrap();
    let ink = t.rgba8_to_cmyk8(&colors).unwrap();
    let (mut sum, mut worst) = (0.0, 0.0f64);
    for (o, c) in ink.chunks_exact(4).zip(colors.chunks_exact(4)) {
        let want = t.eval(&from_u8([c[0], c[1], c[2]]));
        for k in 0..4 {
            let d = (o[k] as f64 - want[k].clamp(0.0, 1.0) * 255.0).abs();
            sum += d;
            worst = worst.max(d);
        }
    }
    assert!(sum / (ink.len() as f64) < 1.0 && worst < 12.0, "mean {} worst {worst}", sum / ink.len() as f64);
    let t = between(press, builtin_profile(builtin::SRGB), REL, true).unwrap();
    let rgb = t.cmyk8_to_rgba8(&colors).unwrap();
    let mut sum = 0.0;
    for (o, c) in rgb.chunks_exact(4).zip(colors.chunks_exact(4)) {
        let want = t.eval(&[0, 1, 2, 3].map(|k| c[k] as f64 / 255.0));
        sum += (0..3).map(|k| (o[k] as f64 - want[k].clamp(0.0, 1.0) * 255.0).abs()).sum::<f64>();
    }
    assert!(sum / (rgb.len() as f64) < 1.0, "mean {}", sum / rgb.len() as f64);
}

#[test]
fn dither_keeps_the_mean_and_does_not_depend_on_threads() {
    let t = between(builtin_profile(builtin::SRGB), builtin_profile(builtin::PRO_PHOTO), REL, true).unwrap();
    let mut a = [90u8, 120, 200, 255].repeat(40_000);
    let mut b = a.clone();
    t.rgba8(&mut a, true).unwrap();
    rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap().install(|| t.rgba8(&mut b, true)).unwrap();
    assert_eq!(a, b);
    let want = t.eval3(from_u8([90, 120, 200]));
    for k in 0..3 {
        let mean = a.chunks_exact(4).map(|p| p[k] as f64).sum::<f64>() / 40_000.0;
        assert!((mean - want[k] * 255.0).abs() < 0.03, "{mean} {}", want[k] * 255.0);
    }
    // White and black are exact values, so they get no noise.
    let mut w = [255u8, 255, 255, 255, 0, 0, 0, 255].repeat(1000);
    let before = w.clone();
    t.rgba8(&mut w, true).unwrap();
    assert_eq!(w, before);
}

#[test]
fn the_ink_model_prints_the_solid_inks_and_the_dot_gain_of_the_press() {
    let press = Press::coated();
    let m = Model::new(&press).unwrap();
    let paper = lab_to_xyz(press.solids[0]);
    let absolute = |ink: [f64; 4]| {
        let v = lab_to_xyz(m.lab(ink));
        xyz_to_lab([0, 1, 2].map(|j| v[j] / D50[j] * paper[j]))
    };
    let inks = [
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 1.0, 0.0],
        [1.0, 0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0, 0.0],
        [1.0, 1.0, 1.0, 0.0],
    ];
    for (ink, want) in inks.into_iter().zip(press.solids) {
        near(absolute(ink), want, 0.01);
    }
    // A 50 % black dot has the reflectance of 66 % black area.
    let y = |k: f64| lab_to_xyz(m.lab([0.0, 0.0, 0.0, k]))[1];
    let seen = (1.0 - y(0.5)) / (1.0 - y(1.0));
    assert!((seen - 0.66).abs() < 1e-3, "{seen}");
}

#[test]
fn the_press_profile_obeys_the_ink_limit_and_reproduces_colors_in_the_gamut() {
    let p = builtin_profile(builtin::COATED);
    for i in [Intent::Perceptual, REL, Intent::Saturation] {
        let t = from_lab(p, i).unwrap();
        for k in 0..4096 {
            let lab = [(k / 256) as f64 * 100.0 / 15.0, (k / 16 % 16) as f64 * 16.0 - 120.0, (k % 16) as f64 * 16.0 - 120.0];
            let c = t.eval(&lab);
            assert!(c[..4].iter().all(|v| (-1e-6..=1.0 + 1e-6).contains(v)), "{lab:?} {c:?}");
            assert!(c[..4].iter().sum::<f64>() <= 3.0, "{lab:?} {c:?}");
        }
        let white = t.eval(&[100.0, 0.0, 0.0]);
        assert!(white[..4].iter().all(|v| *v < 1e-3), "{white:?}");
    }
    // Lab of real ink mixes: the tables give the same color again.
    let (read, write) = (to_lab(p, REL).unwrap(), from_lab(p, REL).unwrap());
    let (mut sum, mut n) = (0.0, 0.0);
    for k in 0..625 {
        let ink = [(k / 125) as f64 * 0.2, (k / 25 % 5) as f64 * 0.2, (k / 5 % 5) as f64 * 0.2, (k % 5) as f64 * 0.12];
        let lab = read.eval(&ink);
        let lab = [lab[0], lab[1], lab[2]];
        sum += delta_e_2000(lab, read.eval3_ink(&write.eval(&lab)));
        n += 1.0;
    }
    assert!(sum / n < 0.6, "mean difference {}", sum / n);
    // A gray ramp stays neutral, and black ink only increases.
    let mut black = -1.0;
    let mut darkest = [100.0, 0.0, 0.0];
    for l in (5..=100).rev().step_by(5) {
        let ink = write.eval(&[l as f64, 0.0, 0.0]);
        let back = read.eval3_ink(&ink);
        if l >= 10 {
            assert!(back[1].hypot(back[2]) < 1.5, "{l} {back:?}");
            darkest = back;
        } else {
            // No ink mix is so dark. The result is the nearest printable color, and that is not the neutral black.
            let want = [l as f64, 0.0, 0.0];
            assert!(delta_e_76(want, back) <= delta_e_76(want, darkest), "{l} {back:?} {darkest:?}");
        }
        assert!(ink[3] >= black - 0.01, "{l}");
        black = ink[3];
    }
}

#[test]
fn black_generation_and_limits_change_the_separation() {
    let make = |black, limit: f64, k: f64| {
        let press = Press { black, ink_limit: limit, black_limit: k, ..Press::coated() };
        Profile::parse(&super::ink::profile(&press).unwrap()).unwrap()
    };
    let gray = |p: &Profile| from_lab(p, REL).unwrap().eval(&[45.0, 0.0, 0.0]);
    let (none, heavy) = (gray(&make(BlackGeneration::None, 3.0, 1.0)), gray(&make(BlackGeneration::Maximum, 2.4, 0.9)));
    assert!(none[3] < 0.02 && heavy[3] > 0.5 && heavy[0] < none[0] - 0.3, "{none:?} {heavy:?}");
    let p = make(BlackGeneration::Medium, 2.4, 0.8);
    let dark = from_lab(&p, REL).unwrap().eval(&[0.0; 3]);
    assert!(dark[3] <= 0.8001 && dark[..4].iter().sum::<f64>() <= 2.4, "{dark:?}");
    for bad in [Press { ink_limit: 9.0, ..Press::coated() }, Press { gain: [f64::NAN; 4], ..Press::coated() }] {
        assert!(super::ink::profile(&bad).is_err());
    }
}

/// The parser and the transforms must not panic for any damaged profile.
#[test]
fn damaged_profiles_give_an_error_or_a_safe_profile() {
    let use_it = |b: &[u8]| {
        if let Ok(p) = Profile::parse(b) {
            for i in [Intent::Perceptual, Intent::AbsoluteColorimetric] {
                for t in [to_lab(&p, i), from_lab(&p, i), between(&p, builtin_profile(0), i, true), round_trip(&p, i)].into_iter().flatten() {
                    let _ = t.eval(&[0.3, 0.9, 0.1, 0.5]);
                }
            }
            let _ = super::profiles::details(&p);
        }
    };
    for i in [0, 7, 8, 9] {
        for v in [Version::V2, Version::V4] {
            let good = builtin::build(i, v).unwrap();
            let step = (good.len() / 700).max(1);
            for n in (0..good.len()).step_by(step) {
                assert!(n >= 132 || Profile::parse(&good[..n]).is_err());
                use_it(&good[..n]);
            }
            for at in (0..good.len()).step_by(step) {
                for x in [0x01, 0x80, 0xff] {
                    let mut b = good.clone();
                    b[at] ^= x;
                    use_it(&b);
                }
            }
        }
    }
    // Sizes near the numeric limit.
    let good = builtin::build(9, Version::V2).unwrap();
    for at in 128..good.len().min(420) {
        let mut b = good.clone();
        b[at] = 0xff;
        use_it(&b);
    }
    assert!(Profile::parse(&vec![0; super::icc::MAX_PROFILE_BYTES + 1]).is_err());
}

#[test]
fn the_reader_knows_optional_tags_and_all_text_types() {
    let mut w = Writer::new(Version::V4, Class::Display, Space::Rgb, Space::Xyz, "Größe 日本");
    for (sig, v) in [(b"rXYZ", [0.4, 0.2, 0.0]), (b"gXYZ", [0.4, 0.7, 0.1]), (b"bXYZ", [0.1642, 0.1, 0.7249])] {
        w.tag(sig, super::writer::xyz(v));
    }
    for sig in [b"rTRC", b"gTRC", b"bTRC"] {
        w.tag(sig, super::writer::curve(&Curve::srgb(), Version::V4));
    }
    w.tag(b"cicp", vec![b'c', b'i', b'c', b'p', 0, 0, 0, 0, 12, 13, 0, 1]);
    let mut chrm = b"chrm\0\0\0\0\0\x03\0\0".to_vec();
    for v in [0.64f64, 0.33, 0.3, 0.6, 0.15, 0.06] {
        chrm.extend(((v * 65536.0) as u32).to_be_bytes());
    }
    w.tag(b"chrm", chrm);
    let p = Profile::parse(&w.finish()).unwrap();
    assert_eq!((p.description.as_str(), p.cicp), ("Größe 日本", Some([12, 13, 0, 1])));
    assert_eq!(p.chromaticities.len(), 3);
    assert!((p.chromaticities[1][1] - 0.6).abs() < 1e-4);
    // Version 2 has an ASCII name and a Unicode name. The reader takes the ASCII name.
    let old = Profile::parse(&Writer::new(Version::V2, Class::Display, Space::Gray, Space::Xyz, "Größe").finish());
    assert!(old.unwrap_err().contains("no color data"));
}

#[test]
fn a_file_keeps_its_pixels_and_gets_the_profile() {
    let icc = builtin::get(builtin::DISPLAY_P3).bytes.clone();
    for ext in ["png", "jpg", "tif", "webp"] {
        let mut s = session(33, 21, [200, 60, 20]);
        s.v5.color.document_profile = Some(icc.clone());
        let encode =
            |s: &StudioSession, params: Value| s.encode_document(&SaveRequest { ext, quality: 90, scale_pct: 100, params: &params }).unwrap();
        let with = encode(&s, json!({}));
        assert_eq!(super::embed::read(&with).as_deref(), Some(&**icc), "{ext}");
        let without = encode(&s, json!({"embedProfile": false}));
        assert_eq!(super::embed::read(&without), None, "{ext}");
        let (a, b) = (image::load_from_memory(&with).unwrap().to_rgba8(), image::load_from_memory(&without).unwrap().to_rgba8());
        assert!(a == b, "{ext}: the pixels changed");
        // The profile comes back with the file, and the pixels do not change.
        let mut t = session(1, 1, [0; 3]);
        t.open_bytes(&format!("x.{ext}"), &with, None).unwrap();
        assert_eq!(t.v5.color.document_profile.as_deref(), Some(&*icc), "{ext}");
        assert_eq!(t.composite_output().data, b.into_raw(), "{ext}");
        assert!(!t.dirty);
        // A document without a profile gets one only on request.
        s.v5.color.document_profile = None;
        assert_eq!(super::embed::read(&encode(&s, json!({}))), None, "{ext}");
        assert!(super::embed::read(&encode(&s, json!({"embedProfile": true}))).is_some(), "{ext}");
        assert!(s.encode_document(&SaveRequest { ext, quality: 90, scale_pct: 100, params: &json!({"embedProfile": 3}) }).is_err());
        // Damaged files: no panic, and no change when the format is not clear.
        for n in 0..with.len().min(900) {
            let _ = super::embed::read(&with[..n]);
            let _ = super::embed::write(with[..n].to_vec(), |_| Some(icc.to_vec()));
            let mut bad = with.clone();
            bad[n] ^= 0xff;
            let _ = super::embed::read(&bad);
            let _ = super::embed::write(bad, |_| Some(icc.to_vec()));
        }
    }
}

#[test]
fn a_large_profile_uses_many_jpeg_segments() {
    let icc = builtin::get(builtin::COATED).bytes.clone();
    assert!(icc.len() > 3 * 65519);
    let s = session(8, 8, [9, 9, 9]);
    let jpg = s.encode_document(&SaveRequest { ext: "jpg", quality: 90, scale_pct: 100, params: &json!({}) }).unwrap();
    let out = super::embed::write(jpg, |_| Some(icc.to_vec()));
    assert_eq!(super::embed::read(&out).as_deref(), Some(&**icc));
    assert!(image::load_from_memory(&out).is_ok());
}

#[test]
fn a_psd_file_holds_the_profile_in_a_resource() {
    let icc = builtin::get(builtin::ADOBE_RGB).bytes.clone();
    // Header, no color mode data, one resource with an odd name and odd data, no layers.
    let mut psd = b"8BPS\0\x01\0\0\0\0\0\0\0\x03\0\0\0\x01\0\0\0\x01\0\x08\0\x03\0\0\0\0".to_vec();
    let resource = b"8BIM\x03\xed\x02ab\0\0\0\0\x03xyz\0";
    psd.extend((resource.len() as u32).to_be_bytes());
    psd.extend(resource);
    psd.extend([0, 0, 0, 0, 0, 0, 1, 2, 3]);
    let out = super::embed::write(psd.clone(), |_| Some(icc.to_vec()));
    assert_eq!(super::embed::read(&out).as_deref(), Some(&**icc));
    assert!(out.ends_with(&[0, 0, 0, 0, 0, 0, 1, 2, 3]));
    assert_eq!(super::embed::write(out.clone(), |_| Some(vec![1; 200])), out, "an existing profile stays");
    for n in 0..psd.len() {
        let _ = super::embed::write(psd[..n].to_vec(), |_| Some(icc.to_vec()));
    }
}

#[test]
fn assign_changes_only_the_profile() {
    let mut s = session(10, 10, [10, 200, 30]);
    let before = s.composite_output().data;
    let r = run(&mut s, "edit.assignProfile", json!({"profile": "Display P3"})).unwrap();
    assert_eq!((r["profile"].as_str(), r["pixelsChanged"].as_bool()), (Some("Display P3 (RattleCraft)"), Some(false)));
    assert_eq!(s.composite_output().data, before);
    assert_eq!(s.past.len(), 1);
    // The canvas shows the other color.
    assert_ne!(s.composite_rgba().data, before);
    run(&mut s, "edit.assignProfile", json!({"profile": "None"})).unwrap();
    assert!(s.v5.color.document_profile.is_none());
    assert_eq!(s.composite_rgba().data, before);
    // Errors change nothing.
    let steps = s.past.len();
    for bad in [json!({"profile": "Gray Gamma 2.2"}), json!({"profile": "x"}), json!({"path": "/no/file.icc"}), json!({"profile": 7})] {
        assert!(run(&mut s, "edit.assignProfile", bad).is_err());
    }
    assert_eq!(s.past.len(), steps);
}

#[test]
fn convert_changes_all_colors_in_one_undo_step() {
    let orange = Rgba8::new(255, 128, 0, 255);
    let mut s = session(16, 16, [255, 128, 0]);
    let mut l = Layer::new_raster(7, "Ebene é".as_bytes(), 16, 16, orange);
    l.fill = FillSpec::Solid { color: orange };
    l.effects.stroke_color = orange;
    l.flags.locked_all = true;
    s.doc.layers.push(l);
    let shadow = Shadow {
        enabled: true,
        blend: BlendMode::Normal,
        color: [255, 128, 0],
        opacity: 0.5,
        angle_deg: 120.0,
        use_global_light: false,
        distance: 1.0,
        spread: 0.0,
        size: 1.0,
        contour: Contour::default(),
        noise: 0.0,
        knocks_out: true,
    };
    let style = LayerStyle { drop_shadows: vec![shadow], ..Default::default() };
    s.v5.compositor.styles.insert(7, style);
    s.v5.compositor.fills.insert(7, EffectFill::Color([255, 128, 0]));
    s.type_specs.insert(7, crate::text_engine::TypeLayerSpec { color: orange, ..Default::default() });
    let before = s.doc.layers[1].pixels.data.clone();
    let look = s.composite_rgba().data;

    let r = run(&mut s, "edit.convertToProfile", json!({"profile": "Adobe RGB compatible", "dither": false})).unwrap();
    assert_eq!((r["pixelsChanged"].as_bool(), r["layers"].as_u64()), (Some(true), Some(2)));
    let t = between(builtin_profile(builtin::SRGB), builtin_profile(builtin::ADOBE_RGB), REL, true).unwrap();
    let want = to_u8(t.eval3(from_u8([255, 128, 0])));
    let l = &s.doc.layers[1];
    assert_eq!(l.pixels.data[..3], want);
    assert_eq!(l.fill, FillSpec::Solid { color: Rgba8::new(want[0], want[1], want[2], 255) });
    assert_eq!([l.effects.stroke_color.r, l.effects.stroke_color.g, l.effects.stroke_color.b], want);
    assert_eq!(s.v5.compositor.styles[&7].drop_shadows[0].color, want);
    assert!(matches!(s.v5.compositor.fills[&7], EffectFill::Color(c) if c == want));
    assert_eq!(s.type_specs[&7].color.g, want[1]);
    assert_eq!(super::profiles::document(&s).profile.description, "Compatible with Adobe RGB (1998)");
    // The appearance stays: at most one step of rounding for this color.
    assert!(s.composite_rgba().data.iter().zip(&look).all(|(a, b)| a.abs_diff(*b) <= 1));
    assert_eq!(s.past.len(), 1);
    assert!(s.undo());
    assert_eq!(s.doc.layers[1].pixels.data, before);
}

/// Only a document with 16 or 32 bits has exact pixels in the area `deep`.
#[test]
fn a_16_bit_document_converts_its_exact_pixels_one_time() {
    let mut s = session(16, 16, [255, 128, 0]);
    s.bit_depth = crate::rt_core::color::BitDepth::U16;
    let id = s.doc.layers[0].id;
    let exact = DeepBuffer::from_surface(&s.doc.layers[0].pixels);
    crate::studio5::deep::store(&mut s, id, exact).unwrap();
    run(&mut s, "edit.convertToProfile", json!({"profile": "Adobe RGB compatible", "dither": false})).unwrap();
    let t = between(builtin_profile(builtin::SRGB), builtin_profile(builtin::ADOBE_RGB), REL, true).unwrap();
    let want = t.eval3(from_u8([255, 128, 0]));
    let got = crate::studio5::deep::resolve(&s, id).unwrap().rgba;
    // One step of 16 bits is 0.000015.
    assert!((0..3).all(|k| (got[k] as f64 - want[k]).abs() < 1e-5), "{:?} is not {want:?}", &got[..3]);
    let px = &s.doc.layers[0].pixels.data;
    assert!((0..3).all(|k| px[k].abs_diff(to_u8(want)[k]) <= 1), "{:?}", &px[..4]);
}

#[test]
fn convert_to_gray_and_ink_and_the_errors() {
    let mut s = session(12, 12, [30, 90, 220]);
    run(&mut s, "edit.convertToProfile", json!({"profile": "Gray Gamma 2.2"})).unwrap();
    assert_eq!(s.color_mode, ColorMode::Gray);
    let p = s.composite_output().data;
    assert!(p.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]));

    let mut s = session(12, 12, [0, 255, 0]);
    let r = run(&mut s, "edit.convertToProfile", json!({"profile": "Press", "dither": false})).unwrap();
    assert_eq!((s.color_mode, r["colorSpace"].as_str()), (ColorMode::Cmyk, Some("CMYK")));
    // The color is a printable green now, and the ink values are stable.
    let once = to_press_cmyk(&s, &s.composite_output()).unwrap();
    run(&mut s, "edit.convertToProfile", json!({"profile": "Press", "dither": false})).unwrap();
    let twice = to_press_cmyk(&s, &s.composite_output()).unwrap();
    assert!(once.iter().zip(&twice).all(|(a, b)| a.abs_diff(*b) <= 6), "{:?} {:?}", &once[..4], &twice[..4]);

    let mut s = session(4, 4, [1, 2, 3]);
    for bad in [json!({"profile": "Lab D50"}), json!({"intent": "best"}), json!({"dither": 1}), json!({"profile": "File"})] {
        assert!(run(&mut s, "edit.convertToProfile", bad).is_err());
    }
    s.bit_depth = crate::rt_core::color::BitDepth::F32;
    assert!(run(&mut s, "edit.convertToProfile", json!({"profile": "Press"})).unwrap_err().contains("32-bit"));
    assert!(s.past.is_empty() && !s.dirty && s.v5.color.document_profile.is_none());
}

#[test]
fn flatten_and_convert_make_one_undo_step() {
    let mut s = session(8, 8, [255, 0, 0]);
    s.doc.layers.push(Layer::new_raster(9, b"top", 8, 8, Rgba8::new(0, 0, 255, 128)));
    run(&mut s, "edit.convertToProfile", json!({"profile": "Display P3", "flatten": true})).unwrap();
    assert_eq!((s.doc.layers.len(), s.past.len()), (1, 1));
    s.undo();
    assert_eq!(s.doc.layers.len(), 2);
}

#[test]
fn the_soft_proof_shows_the_press_and_the_warning_marks_bright_colors() {
    let mut s = session(4, 4, [0, 255, 0]);
    assert_eq!(s.composite_rgba().data[..3], [0, 255, 0]);
    let r = run(&mut s, "view.proofSetup", json!({})).unwrap();
    assert_eq!((r["enabled"].as_bool(), r["device"].as_str()), (Some(true), Some("RattleCraft Coated 300 %")));
    let proof = s.composite_rgba().data;
    assert!(proof[0] > 30 && proof[1] < 210, "no press prints this green: {:?}", &proof[..3]);
    // The output and the history do not change.
    assert_eq!(s.composite_output().data[..3], [0, 255, 0]);
    assert!(s.past.is_empty() && !s.dirty);
    run(&mut s, "view.gamutWarning", json!({"enabled": true, "color": "#ff00ff"})).unwrap();
    assert_eq!(s.composite_rgba().data[..3], [255, 0, 255]);
    let mut gray = session(4, 4, [128, 120, 110]);
    run(&mut gray, "view.gamutWarning", json!({"color": "#ff00ff"})).unwrap();
    assert!(gray.gamut_warning);
    let c = gray.composite_rgba().data;
    assert!((c[0].abs_diff(128) <= 1) && c[1].abs_diff(120) <= 1 && c[2].abs_diff(110) <= 1, "{:?}", &c[..3]);
    run(&mut s, "view.proofColors", json!({})).unwrap();
    run(&mut s, "view.gamutWarning", json!({"enabled": false})).unwrap();
    assert_eq!(s.composite_rgba().data[..3], [0, 255, 0]);
}

#[test]
fn paper_and_black_ink_simulation_change_white_and_black() {
    let view = |c: [u8; 3], p: Value| {
        let mut s = session(2, 2, c);
        run(&mut s, "view.proofSetup", p).unwrap();
        let d = s.composite_rgba().data;
        [d[0], d[1], d[2]]
    };
    assert_eq!(view([255; 3], json!({})), [255; 3]);
    let paper = view([255; 3], json!({"simulatePaper": true}));
    assert!(paper[0] < 245 && paper[2] > paper[0], "the paper is a little blue: {paper:?}");
    assert!(view([0; 3], json!({}))[0] < 6);
    let black = view([0; 3], json!({"simulateBlackInk": true}));
    assert!((15..60).contains(&black[0]), "{black:?}");
}

/// A device cannot hold values outside of 0..1, also when its profile has only curves and a matrix.
#[test]
fn an_rgb_proof_device_limits_the_colors_to_its_gamut() {
    let (wide, p3) = (builtin_profile(builtin::PRO_PHOTO), builtin_profile(builtin::DISPLAY_P3));
    let green = [0.0, 1.0, 0.0];
    let (outside, limit) = (to_lab(wide, REL).unwrap().eval3(green), to_lab(p3, REL).unwrap().eval3(green));
    let trip = round_trip(p3, REL).unwrap();
    near(trip.eval3(outside), limit, 0.01);
    assert!(delta_e_2000(outside, limit) > 5.0);
    // Colors in the gamut stay exact.
    for c in cube(5) {
        let lab = to_lab(p3, REL).unwrap().eval3(c);
        near(trip.eval3(lab), lab, 1e-6);
    }
    let step = |profile: &'static Profile| Step { profile, intent: REL, bpc: false };
    let proof = link(&[step(wide), step(p3), step(p3), step(wide)]).unwrap();
    near(proof.eval3(green), between(p3, wide, REL, false).unwrap().eval3(green), 1e-6);
}

#[test]
fn the_panel_of_the_user_interface_still_selects_the_proof() {
    let mut s = session(2, 2, [0, 255, 0]);
    s.v5.color.document_profile = Some(builtin::get(builtin::PRO_PHOTO).bytes.clone());
    let plain = s.composite_rgba().data;
    s.proof_profile = ColorProfile::DisplayP3;
    assert!(super::view::current(&s).proof);
    assert_eq!(super::view::current(&s).target.profile.description, "Display P3 (RattleCraft)");
    s.gamut_warning = true;
    assert_eq!(s.composite_rgba().data[..3], [148, 163, 184]);
    s.gamut_warning = false;
    s.proof_profile = ColorProfile::Srgb;
    assert_eq!(s.composite_rgba().data, plain);
    run(&mut s, "view.proofSetup", json!({"profile": "Adobe RGB compatible"})).unwrap();
    assert_eq!(s.proof_profile, ColorProfile::AdobeRgb);
    run(&mut s, "view.proofColors", json!({"enabled": false})).unwrap();
    assert!(!super::view::current(&s).proof);
}

#[test]
fn transparent_pixels_print_as_paper_and_ink_stays_below_the_limit() {
    let mut s = session(4, 1, [0; 3]);
    s.v5.color.settings.bpc = true;
    let mut px = Surface::blank(3, 1);
    px.set_pixel(1, 0, Rgba8::new(0, 0, 0, 255));
    px.set_pixel(2, 0, Rgba8::new(255, 255, 255, 255));
    let ink = to_press_cmyk(&s, &px).unwrap();
    assert_eq!((&ink[..4], &ink[8..12]), (&[0u8; 4][..], &[0u8; 4][..]));
    let total: u32 = ink[4..8].iter().map(|v| *v as u32).sum();
    assert!((680..=765).contains(&total), "{ink:?}");
    // `Surface::blank` makes one pixel at least, so an empty picture needs its own data.
    assert_eq!(to_press_cmyk(&s, &Surface::blank(0, 0)).unwrap(), [0u8; 4]);
    let empty = Surface { w: 0, h: 0, data: Vec::new(), ..Surface::blank(1, 1) };
    assert_eq!(to_press_cmyk(&s, &empty).unwrap(), Vec::<u8>::new());
    let back = from_press_cmyk(&s, None, &ink).unwrap();
    assert!(back[..4] == [255; 4] && back[4] < 8, "{back:?}");
}

#[test]
fn settings_policies_and_project_data() {
    let mut s = session(5, 5, [10, 200, 30]);
    let r = run(&mut s, "edit.colorSettings", json!({"workingRgb": "Display P3", "rgbPolicy": "convertToWorking", "intent": "perceptual"})).unwrap();
    assert_eq!((r["workingRgb"].as_str(), r["intent"].as_str()), (Some("Display P3 (RattleCraft)"), Some("perceptual")));
    assert!(run(&mut s, "edit.colorSettings", json!({"workingCmyk": "sRGB"})).is_err());
    // A file with another profile changes to the working space when the policy says so.
    let mut a = session(5, 5, [10, 200, 30]);
    a.v5.color.document_profile = Some(builtin::get(builtin::ADOBE_RGB).bytes.clone());
    let png = a.encode_document(&SaveRequest { ext: "png", quality: 90, scale_pct: 100, params: &json!({}) }).unwrap();
    s.open_bytes("a.png", &png, None).unwrap();
    assert_eq!(super::profiles::document(&s).profile.description, "Display P3 (RattleCraft)");
    assert_ne!(s.composite_output().data[..3], [10, 200, 30]);
    assert!(!s.dirty && s.past.is_empty() && s.history_labels.len() == 1);
    run(&mut s, "edit.colorSettings", json!({"rgbPolicy": "off"})).unwrap();
    s.open_bytes("a.png", &png, None).unwrap();
    assert!(s.v5.color.document_profile.is_none());
    assert_eq!(s.composite_output().data[..3], [10, 200, 30]);

    // The project file and the undo history keep the profiles. Settings are not in them.
    let chunks = a.v5.color.save_chunks();
    let mut state = State::default();
    state.load_chunks(&chunks).unwrap();
    assert_eq!(state.document_profile, a.v5.color.document_profile);
    assert!(state.load_chunks(&[crate::studio5::Chunk::new("profile", vec![1, 2, 3])]).is_err());
    let snapshot = a.v5.color.clone();
    a.v5.color.document_profile = None;
    a.v5.color.settings.dither = false;
    a.v5.color.restore_from(&snapshot);
    assert!(a.v5.color.document_profile.is_some() && !a.v5.color.settings.dither);
}

#[test]
fn profiles_save_and_load_through_the_file_policy() {
    let dir = std::env::temp_dir().join(format!("rc-color-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = session(4, 4, [200, 10, 10]);
    s.io = crate::io_policy::IoPolicy::confined(&dir, &dir).unwrap();
    let path = |n: &str| dir.join(n).display().to_string();
    let r = run(&mut s, "edit.saveProfile", json!({"profile": "Display P3", "version": "2", "path": path("p3 é.icc")})).unwrap();
    assert_eq!(r["version"], "2.4.0");
    let r = run(&mut s, "edit.loadProfile", json!({"path": path("p3 é.icc")})).unwrap();
    assert_eq!((r["use"].as_str(), r["colorSpace"].as_str()), (Some("document"), Some("RGB")));
    run(&mut s, "edit.saveProfile", json!({"profile": "Press", "path": path("press.icc")})).unwrap();
    let r = run(&mut s, "edit.loadProfile", json!({"path": path("press.icc")})).unwrap();
    assert_eq!(r["use"], "press");
    assert!(s.v5.color.press_profile.is_some());
    let info = run(&mut s, "edit.profileInfo", json!({"path": path("press.icc")})).unwrap();
    assert_eq!((info["colorSpace"].as_str(), info["readTables"].as_array().unwrap().len()), (Some("CMYK"), 3));
    assert!(run(&mut s, "edit.loadProfile", json!({"path": "/etc/passwd"})).is_err());
    assert!(run(&mut s, "edit.loadProfile", json!({})).unwrap_err().contains("path"));
    assert!(run(&mut s, "edit.saveProfile", json!({"profile": "Press", "version": "4", "path": path("x.icc")})).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn helper_commands_give_known_values() {
    let mut s = session(4, 4, [0; 3]);
    let v = run(&mut s, "image.colorValues", json!({"color": "#ff0000"})).unwrap();
    assert_eq!((v["nearestName"]["name"].as_str(), v["hex"].as_str()), (Some("red"), None));
    assert!((v["lab"][0].as_f64().unwrap() - 54.29).abs() < 0.02);
    assert!(v["cmyk"][1].as_f64().unwrap() > 90.0 && v["cmyk"][0].as_f64().unwrap() < 1.0, "{v}");
    let v = run(&mut s, "image.contrastCheck", json!({"color": "#777777"})).unwrap();
    assert_eq!((v["aaNormalText"].as_bool(), v["nearestColor"].as_str()), (Some(false), Some("#767676")));
    let v = run(&mut s, "image.colorHarmony", json!({"color": "#ff0000", "perceptual": false})).unwrap();
    assert_eq!(v["hex"], json!(["#ff0000", "#00ffff"]));
    let v = run(&mut s, "image.convertColors", json!({"colors": [[100, 0, 0]], "from": "Lab D50", "to": "sRGB"})).unwrap();
    assert!((v["colors"][0][1].as_f64().unwrap() - 255.0).abs() < 0.01);
    assert!(run(&mut s, "image.convertColors", json!({"colors": [[1, 2]]})).unwrap_err().contains("3 numbers"));
    assert_eq!(run(&mut s, "image.colorDifference", json!({"color": "#123456", "reference": "#123456"})).unwrap()["deltaE2000"], 0.0);
    let v = run(&mut s, "image.colorTemperature", json!({"kelvin": 2000})).unwrap();
    assert!(v["rgb"][0] == 255 && v["rgb"][2].as_u64().unwrap() < 60, "{v}");
    // Each command works without parameters, or names the parameter that it needs.
    for c in COMMANDS {
        if matches!(c.id, "edit.saveProfile" | "edit.customCmyk") {
            continue;
        }
        if let Err(e) = run(&mut session(4, 4, [9; 3]), c.id, json!({})) {
            assert!(e.contains("Missing `"), "{}: {e}", c.id);
        }
    }
}

#[test]
fn the_gamut_mesh_is_closed_and_a_larger_space_has_a_larger_volume() {
    let volume = |i: usize| super::gamut::mesh(builtin_profile(i), 12).unwrap();
    let (srgb, p3, press) = (volume(builtin::SRGB), volume(builtin::DISPLAY_P3), volume(builtin::COATED));
    // Published volumes: about 830 000 for sRGB and 1 200 000 for Display P3.
    assert!((760_000.0..870_000.0).contains(&srgb.volume), "{}", srgb.volume);
    assert!(p3.volume > 1.3 * srgb.volume, "{}", p3.volume);
    assert!((300_000.0..520_000.0).contains(&press.volume), "{}", press.volume);
    for m in [&srgb, &press] {
        assert!(m.triangles.iter().flatten().all(|i| (*i as usize) < m.vertices.len()));
        assert_eq!(m.vertices.len(), m.colors.len());
    }
    assert!(super::gamut::mesh(builtin_profile(builtin::GRAY_GAMMA), 4).is_err());
}

#[test]
fn profile_data_from_another_area_is_checked() {
    let mut s = session(4, 4, [1, 2, 3]);
    s.v5.color.document_profile = Some(Arc::new(vec![1, 2, 3]));
    s.v5.color.press_profile = Some(builtin::get(builtin::SRGB).bytes.clone());
    assert_eq!(super::profiles::document(&s).profile.description, "sRGB (RattleCraft)");
    assert_eq!(super::profiles::press(&s).profile.space, Space::Cmyk);
    let _ = s.composite_rgba();
    assert!(Loaded::new(vec![0; 10]).is_err());
}

impl Transform {
    fn eval3_ink(&self, ink: &[f64]) -> Vec3 {
        let c = self.eval(&ink[..4]);
        [c[0], c[1], c[2]]
    }
}
