use std::sync::Arc;

use serde_json::json;

use super::super::native::{NativeBuffer, Samples, Space};
use super::super::palette::hash2;
use super::tiff::{Method, Options as TiffOptions};
use super::*;

const SPACES: [Space; 4] = [Space::Gray, Space::Rgb, Space::Cmyk, Space::Lab];

/// Smooth values with noise in the low bits, so that each bit of the format matters.
fn sample(w: u32, h: u32, space: Space, depth: BitDepth, alpha: bool) -> NativeBuffer {
    let n = space.colors() + 1;
    let code = |i: usize| -> u32 {
        let (x, y, c) = ((i / n) as u32 % w, (i / n) as u32 / w, i % n);
        if c + 1 == n && !alpha {
            u32::MAX
        } else {
            x.wrapping_mul(90_000_000).wrapping_add(y.wrapping_mul(41_000_000)).wrapping_add((c as u32).wrapping_mul(700_000_000))
                ^ hash2(x, y, c as u32) >> 9
        }
    };
    let len = (w * h) as usize * n;
    let samples = match depth {
        BitDepth::U8 => Samples::U8(Arc::new((0..len).map(|i| (code(i) >> 24) as u8).collect())),
        BitDepth::U16 => Samples::U16(Arc::new((0..len).map(|i| (code(i) >> 16) as u16).collect())),
        _ => Samples::F32(Arc::new(
            (0..len)
                .map(|i| match (i % n + 1 == n, alpha) {
                    (true, false) => 1.0,
                    // An alpha value of 1/4 to 1 keeps the product exact enough for the test.
                    (true, true) => 0.25 + 0.75 * (code(i) as f64 / u32::MAX as f64) as f32,
                    _ => (code(i) as f64 / u32::MAX as f64) as f32 * if space == Space::Rgb || space == Space::Gray { 37.5 } else { 1.0 },
                })
                .collect(),
        )),
    };
    NativeBuffer { w, h, space, samples }
}

fn read(b: &[u8]) -> Image {
    decode(b).expect("a known format").expect("a valid file")
}

/// The decoder must not panic for a short file or for a changed byte.
fn attack(b: &[u8]) {
    attack_some(b, 1);
}

fn attack_some(b: &[u8], step: usize) {
    for n in (0..b.len().min(1200)).step_by(step) {
        let _ = decode(&b[..n]);
    }
    for n in (0..b.len().min(1200)).step_by(step) {
        for flip in [0x01, 0x80, 0xff] {
            let mut c = b.to_vec();
            c[n] ^= flip;
            let _ = decode(&c);
        }
    }
}

#[test]
fn half_floats_convert_in_both_directions() {
    for v in 0..=u16::MAX {
        let f = exr::half_to_f32(v);
        if f.is_nan() {
            assert!(exr::half_to_f32(exr::half_from_f32(f)).is_nan());
        } else if f.is_infinite() {
            assert_eq!(exr::half_from_f32(f) & 0x7fff, 0x7bff);
        } else {
            assert_eq!(exr::half_from_f32(f), v, "{f}");
        }
    }
    let half = |f: f32| exr::half_to_f32(exr::half_from_f32(f));
    assert_eq!((half(1.0), half(0.5), half(65504.0), half(1e9), half(-2.0)), (1.0, 0.5, 65504.0, 65504.0, -2.0));
    // The middle between two numbers rounds to the even number.
    assert_eq!(half(1.0 + 1.0 / 2048.0), 1.0);
    assert_eq!(half(1.0 + 3.0 / 2048.0), 1.0 + 2.0 / 1024.0);
    assert_eq!(half(2.0f32.powi(-25)), 0.0);
    assert_eq!(half(2.0f32.powi(-24)), 2.0f32.powi(-24));
}

#[test]
fn lzw_and_packbits_restore_all_data() {
    let noise: Vec<u8> = (0..70_000u32).map(|i| hash2(i, 3, 1) as u8).collect();
    let text: Vec<u8> = (0..90_000u32).map(|i| (i / 7 % 13 + i % 3) as u8).collect();
    let flat = vec![7u8; 300_000];
    for data in [&noise[..], &text, &flat, &noise[..1], &[], &noise[..3837], &noise[..3838], &noise[..3836]] {
        let small = tiff::lzw_encode(data);
        assert_eq!(tiff::lzw_decode(&small, data.len()).unwrap(), data);
        assert_eq!(tiff::packbits_decode(&tiff::packbits_encode(data), data.len()).unwrap(), data);
    }
    assert!(tiff::lzw_encode(&flat).len() < 2000);
    // The example of the TIFF specification.
    assert_eq!(tiff::lzw_encode(&[7, 7, 7, 8, 8, 7, 7, 6, 6]), [0x80, 0x01, 0xe0, 0x40, 0x80, 0x44, 0x08, 0x0c, 0x06, 0x80, 0x80]);
    let packed = [0xfe, 0xaa, 0x02, 0x80, 0x00, 0x2a, 0xfd, 0xaa, 0x03, 0x80, 0x00, 0x2a, 0x22, 0xf7, 0xaa];
    let plain =
        [0xaa, 0xaa, 0xaa, 0x80, 0, 0x2a, 0xaa, 0xaa, 0xaa, 0xaa, 0x80, 0, 0x2a, 0x22, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa];
    assert_eq!(tiff::packbits_decode(&packed, 24).unwrap(), plain);
}

#[test]
fn tiff_keeps_each_bit_in_all_layouts() {
    for space in SPACES {
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            for alpha in [false, true] {
                let n = sample(37, 29, space, depth, alpha);
                for method in [Method::None, Method::Lzw, Method::Deflate, Method::PackBits] {
                    for (big_endian, tile, planar, predictor) in
                        [(false, 0, false, true), (true, 0, true, true), (true, 16, false, true), (false, 32, true, false)]
                    {
                        let o = TiffOptions { method, predictor, big_endian, tile, planar };
                        let file = tiff::encode(&n, &[], 300.0, &o).unwrap();
                        let got = read(&file);
                        assert_eq!((got.ppi, got.extra.len()), (Some(300.0), 0));
                        if space == Space::Lab && depth == BitDepth::F32 {
                            let (a, b) = (got.native.to_planes(), n.to_planes());
                            assert!(a.data.iter().zip(&b.data).all(|(a, b)| (a - b).abs() < 1e-6));
                        } else {
                            assert!(got.native == n, "{space:?} {depth:?} {alpha} {o:?}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn tiff_reads_small_depths_orientation_and_extra_channels() {
    // A file by hand: 3x2 pixels, 2 channels with 8 bits, the second channel has no meaning.
    let make = |orientation: u32, extra: u32, photometric: u32| {
        let mut b = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
        let tags: [(u16, u16, u32, u32); 11] = [
            (256, 3, 1, 3),
            (257, 3, 1, 2),
            (258, 3, 2, 0x0008_0008),
            (259, 3, 1, 1),
            (262, 3, 1, photometric),
            (273, 4, 1, 146),
            (274, 3, 1, orientation),
            (277, 3, 1, 2),
            (278, 3, 1, 2),
            (279, 4, 1, 12),
            (338, 3, 1, extra),
        ];
        b.extend((tags.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in tags {
            b.extend(tag.to_le_bytes());
            b.extend(kind.to_le_bytes());
            b.extend(count.to_le_bytes());
            b.extend(value.to_le_bytes());
        }
        b.extend([0; 4]);
        assert_eq!(b.len(), 146);
        b.extend([10, 100, 20, 200, 30, 50, 40, 60, 50, 70, 60, 80]);
        b
    };
    let gray = |i: &Image| match &i.native.samples {
        Samples::U8(v) => v.iter().step_by(2).copied().collect::<Vec<u8>>(),
        _ => panic!("8 bits"),
    };
    let i = read(&make(1, 0, 1));
    assert_eq!((gray(&i), i.extra[0].clone()), (vec![10, 20, 30, 40, 50, 60], vec![100, 200, 50, 60, 70, 80]));
    assert_eq!(gray(&read(&make(1, 0, 0))), [245, 235, 225, 215, 205, 195]);
    for (o, want) in [
        (2, [30, 20, 10, 60, 50, 40]),
        (3, [60, 50, 40, 30, 20, 10]),
        (4, [40, 50, 60, 10, 20, 30]),
        (5, [10, 40, 20, 50, 30, 60]),
        (6, [40, 10, 50, 20, 60, 30]),
        (7, [60, 30, 50, 20, 40, 10]),
        (8, [30, 60, 20, 50, 10, 40]),
    ] {
        let i = read(&make(o, 0, 1));
        assert_eq!(gray(&i), want, "orientation {o}");
        assert_eq!((i.native.w, i.native.h), if o >= 5 { (2, 3) } else { (3, 2) });
    }
    // Associated alpha: the color becomes straight.
    let i = read(&make(1, 1, 1));
    assert_eq!(gray(&i)[0], (10.0f32 * 255.0 / 100.0).round() as u8);
    attack(&make(6, 0, 1));
}

#[test]
fn damaged_files_give_errors_and_no_panic() {
    for space in [Space::Rgb, Space::Gray] {
        let deep = sample(9, 5, space, BitDepth::U16, true);
        let float = at_depth(&sample(20, 5, space, BitDepth::F32, false), BitDepth::F32);
        for method in [Method::Lzw, Method::Deflate, Method::PackBits, Method::None] {
            attack(&tiff::encode(&deep, &[], 72.0, &TiffOptions { method, tile: 16, ..TiffOptions::default() }).unwrap());
        }
        attack(&png::encode(&deep, &[], 72.0).unwrap());
        attack(&simple::encode_pfm(&float).unwrap());
        attack(&simple::encode_pnm(&deep, true).unwrap());
        for compression in 0..=4 {
            for tile in [0, 7] {
                // The PIZ decoder makes large tables for each block, so the test takes fewer positions.
                attack_some(&exr::encode(&float, &exr::Options { compression, half: true, tile }).unwrap(), if compression == 4 { 13 } else { 1 });
            }
        }
        if space == Space::Rgb {
            attack(&simple::encode_hdr(&float).unwrap());
        }
    }
    for b in [
        &b"P5 60000 60000 65535 "[..],
        b"PF 16000 16000 -1.0 ",
        b"#?RADIANCE\n\n-Y 16000 +X 16000\n",
        b"P7\nWIDTH 0\nHEIGHT 1\nDEPTH 1\nMAXVAL 65535\nENDHDR\n",
        b"II*\0",
        b"MM\0*\xff\xff\xff\xff",
    ] {
        assert!(decode(b).unwrap().is_err());
    }
}

#[test]
fn png_and_pnm_keep_16_bits() {
    for space in [Space::Gray, Space::Rgb] {
        for alpha in [false, true] {
            let n = sample(301, 7, space, BitDepth::U16, alpha);
            let got = read(&png::encode(&n, &[], 144.0).unwrap());
            assert!(got.native == n);
            assert!((got.ppi.unwrap() - 144.0).abs() < 0.02);
            assert!(read(&simple::encode_pnm(&n, true).unwrap()).native == n);
            if !alpha {
                assert!(read(&simple::encode_pnm(&n, false).unwrap()).native == n);
            }
        }
    }
    let i = read(b"P2 # comment\n3 1\n1023\n0 512 # x\n1023\n");
    assert_eq!(i.native.samples, Samples::U16(Arc::new(vec![0, 65535, 32800, 65535, 65535, 65535])));
    let i = read(b"P1\n3 2\n101\n0 1 0\n");
    assert_eq!(
        (i.native.space, i.native.samples),
        (Space::Bitmap, Samples::U8(Arc::new(vec![0, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255])))
    );
    assert!(decode(b"P5 1 1 255 \0").is_none(), "the base decoder opens 8-bit files");
}

#[test]
fn hdr_and_pfm_keep_their_values() {
    for (w, h) in [(5, 3), (8, 2), (300, 4)] {
        let n = sample(w, h, Space::Rgb, BitDepth::F32, false);
        let file = simple::encode_hdr(&n).unwrap();
        let once = read(&file);
        let (a, b) = (once.native.to_planes(), n.to_planes());
        for (p, q) in a.data.chunks_exact(4).zip(b.data.chunks_exact(4)) {
            let max = q[0].max(q[1]).max(q[2]);
            assert!((0..3).all(|c| (p[c] - q[c]).abs() <= max / 255.0), "{p:?} {q:?}");
        }
        // The second save gives the same file.
        assert_eq!(simple::encode_hdr(&once.native).unwrap(), file);
        for space in [Space::Rgb, Space::Gray] {
            let n = sample(w, h, space, BitDepth::F32, false);
            assert!(read(&simple::encode_pfm(&n).unwrap()).native == n);
        }
    }
}

#[test]
fn exr_keeps_float_and_half_values() {
    for space in [Space::Rgb, Space::Gray] {
        for (w, h) in [(1, 1), (37, 41), (130, 70)] {
            let n = sample(w, h, space, BitDepth::F32, false);
            let halves = match &n.samples {
                Samples::F32(v) => v.iter().map(|v| exr::half_to_f32(exr::half_from_f32(*v))).collect::<Vec<f32>>(),
                _ => Vec::new(),
            };
            for compression in 0..=4 {
                for tile in [0, 32] {
                    let make = |half| exr::encode(&n, &exr::Options { compression, half, tile }).unwrap();
                    assert!(read(&make(false)).native == n, "{space:?} {w}x{h} {compression} {tile}");
                    assert_eq!(read(&make(true)).native.samples, Samples::F32(Arc::new(halves.clone())));
                }
            }
            // The file stores colors with alpha. The division gives back the straight colors.
            let a = sample(w, h, space, BitDepth::F32, true);
            let got = read(&exr::encode(&a, &exr::Options { half: false, ..exr::Options::default() }).unwrap());
            let (p, q) = (got.native.to_planes(), a.to_planes());
            assert!(p.data.iter().zip(&q.data).all(|(a, b)| (a - b).abs() <= b.abs() * 3e-7));
        }
    }
}

fn request<'a>(ext: &'a str, params: &'a Value) -> SaveRequest<'a> {
    SaveRequest { ext, quality: 90, scale_pct: 100, params }
}

#[test]
fn a_document_opens_in_the_mode_of_the_file_and_saves_the_same_values() {
    let none = json!({});
    for space in SPACES {
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            for alpha in [false, true] {
                let n = sample(33, 17, space, depth, alpha);
                let file = tiff::encode(&n, &[], 240.0, &TiffOptions::default()).unwrap();
                let mut s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
                s.open_bytes("bild-ä.tif", &file, None).unwrap();
                assert_eq!((s.doc.w, s.doc.h, s.doc.ppi, depth_of(&s)), (33, 17, 240, depth));
                assert_eq!(super::super::space_of(&s), space);
                let again = read(&s.encode_document(&request("tif", &none)).unwrap());
                if space == Space::Lab && depth == BitDepth::F32 {
                    assert!(again.native.to_planes().data.iter().zip(&n.to_planes().data).all(|(a, b)| (a - b).abs() < 2e-6));
                } else {
                    assert!(again.native == n, "{space:?} {depth:?} {alpha}");
                }
            }
        }
    }
}

#[test]
fn documents_save_in_all_formats() {
    let mut s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
    let n = sample(40, 20, Space::Rgb, BitDepth::U16, false);
    s.open_bytes("a.png", &png::encode(&n, &[], 72.0).unwrap(), None).unwrap();
    assert_eq!(super::super::badge(&s), "RGB/16");
    let none = json!({});
    for ext in ["png", "tif", "ppm", "pnm", "pam"] {
        assert!(read(&s.encode_document(&request(ext, &none)).unwrap()).native == n, "{ext}");
    }
    for ext in ["exr", "hdr", "pfm"] {
        let i = read(&s.encode_document(&request(ext, &none)).unwrap());
        assert_eq!((i.native.w, i.native.h, i.native.samples.depth()), (40, 20, BitDepth::F32), "{ext}");
    }
    let half = SaveRequest { scale_pct: 50, ..request("tif", &none) };
    assert_eq!(read(&s.encode_document(&half).unwrap()).native.w, 20);
    // A document with colors gets one gray value for each pixel, between its color values.
    let gray = read(&s.encode_document(&request("pgm", &none)).unwrap()).native;
    assert_eq!((gray.w, gray.h, gray.space, gray.samples.depth()), (40, 20, Space::Gray, BitDepth::U16));
    for (g, c) in gray.to_planes().data.chunks_exact(gray.stride()).zip(n.to_planes().data.chunks_exact(n.stride())) {
        let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        assert!((low - 1e-3..=high + 1e-3).contains(&g[0]), "{g:?} {c:?}");
    }
    for (ext, bad) in [
        ("pgm", json!({"bits": 12})),
        ("pbm", json!({})),
        ("tif", json!({"compression": "jpeg"})),
        ("tif", json!({"bits": 12})),
        ("exr", json!({"pixelType": 3})),
        ("tif", json!({"tileSize": 17})),
    ] {
        assert!(s.encode_document(&request(ext, &bad)).is_err(), "{ext} {bad}");
    }
    s.dispatch("image.mode.bitmap", &json!({})).unwrap();
    let i = read(&s.encode_document(&request("pbm", &none)).unwrap());
    assert_eq!(i.native.space, Space::Bitmap);
    let png = s.encode_document(&request("png", &none)).unwrap();
    assert_eq!(png[24..26], [1, 0], "a bitmap PNG file has 1 bit and gray values");
}

/// Writes files for the external programs, and compares files that these programs wrote. The
/// directory is in the variable RATTLECRAFT_DEEP_SAMPLES.
#[test]
#[ignore = "needs a directory and external programs"]
fn exchange_files_with_other_programs() {
    let Ok(dir) = std::env::var("RATTLECRAFT_DEEP_SAMPLES") else { return };
    let dir = std::path::Path::new(&dir);
    let s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
    let raw = |n: &NativeBuffer| -> Vec<u8> {
        match &n.samples {
            Samples::U8(v) => v.to_vec(),
            Samples::U16(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
            Samples::F32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        }
    };
    let put = |name: String, file: Vec<u8>, n: &NativeBuffer| {
        s.io.write(dir.join(format!("{name}.raw")), &raw(n)).unwrap();
        s.io.write(dir.join(name), &file).unwrap();
    };
    for space in SPACES {
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            for alpha in [false, true] {
                let n = sample(61, 47, space, depth, alpha);
                for (i, method) in [Method::None, Method::Lzw, Method::Deflate, Method::PackBits].into_iter().enumerate() {
                    for (k, (big_endian, tile, planar)) in
                        [(false, 0, false), (true, 0, false), (false, 32, false), (false, 0, true)].into_iter().enumerate()
                    {
                        let o = TiffOptions { method, predictor: true, big_endian, tile, planar };
                        put(format!("{space:?}_{depth:?}_{alpha}_{i}_{k}.tif"), tiff::encode(&n, &[], 300.0, &o).unwrap(), &n);
                    }
                }
                if depth == BitDepth::F32 && matches!(space, Space::Rgb | Space::Gray) {
                    for compression in 0..=4 {
                        for (tile, half) in [(0, false), (0, true), (16, false)] {
                            let o = exr::Options { compression, half, tile };
                            put(format!("{space:?}_{alpha}_{compression}_{tile}_{half}.exr"), exr::encode(&n, &o).unwrap(), &n);
                        }
                    }
                    if !alpha {
                        put(format!("{space:?}.pfm"), simple::encode_pfm(&n).unwrap(), &n);
                    }
                    if space == Space::Rgb && !alpha {
                        put("Rgb.hdr".into(), simple::encode_hdr(&n).unwrap(), &n);
                    }
                }
                if depth == BitDepth::U16 && matches!(space, Space::Rgb | Space::Gray) {
                    put(format!("{space:?}_{alpha}.png"), png::encode(&n, &[], 300.0).unwrap(), &n);
                    put(format!("{space:?}_{alpha}.pam"), simple::encode_pnm(&n, true).unwrap(), &n);
                }
            }
        }
    }
    // Files from the other programs: the script writes the expected values beside them.
    for path in s.io.read_dir(dir.join("in")).unwrap_or_default() {
        if path.extension().is_some_and(|e| e == "raw") {
            continue;
        }
        let want = s.io.read(format!("{}.raw", path.display())).unwrap();
        let got = match decode(&s.io.read(&path).unwrap()) {
            Some(Ok(i)) => i,
            other => panic!("{}: {:?}", path.display(), other.map(|r| r.err())),
        };
        let got = raw(&got.native);
        let same = got == want;
        println!("{} {}", if same { "equal" } else { "DIFFERENT" }, path.display());
        assert!(same, "{}: {} and {} bytes", path.display(), got.len(), want.len());
    }
}
