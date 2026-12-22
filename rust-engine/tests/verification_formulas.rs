//! Connects the AnTT definitions and theorems in `verification/src` with the engine functions.
//!
//! `vectors_agree_with_the_engine` compares values of the AnTT definitions with the engine.
//! `tools/check_proofs.py --write-vectors` calculates these values from the `.antt` files.
//! The other tests check the conclusion of each theorem on the engine function itself. The
//! comment above each test names the theorems. These tests are not proofs.

use rattlecraft_engine::io_policy::IoPolicy;
use rattlecraft_engine::rt_core::algo::{add_noise, apply_invert_pixel, apply_posterize_ch, apply_threshold_pixel, render_clouds};
use rattlecraft_engine::rt_core::color::{BlendMode, Rgba8, blend_channel, clamp_u8_u32, lerp_u8, luma_u8};
use rattlecraft_engine::rt_core::doc::{Document, Layer, ShapeKind, ShapeStyle};
use rattlecraft_engine::rt_core::engine::HistoryStack;
use rattlecraft_engine::rt_core::format::{bmp_row_stride, decode_rcraft, encode_bmp24, encode_png_rgba, encode_rcraft};
use rattlecraft_engine::rt_core::geom::{
    Anchor, MAX_DIM, Rect, TILE_SIZE, canvas_resize_offset, clamp_u32, intersect_rect, max_u32, min_u32, tile_of_pixel, tiles_needed,
};
use rattlecraft_engine::rt_core::paint::{BrushMode, BrushParams, stroke_segment};
use rattlecraft_engine::rt_core::psd::{encode_psd, packbits_decode, packbits_encode_row};
use rattlecraft_engine::rt_core::raster::{Mask8, Surface, rgba_index};
use rattlecraft_engine::rt_core::retouch::{clone_stamp_segment, solarize_channel, stretch_channel_u8};
use rattlecraft_engine::rt_core::vector::rasterize_shape;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio_pro3::Lut3D;
use rattlecraft_engine::studio5::edit::mix;
use rattlecraft_engine::studio5::motion::audio::{Format, riff_size, write_wav};
use rattlecraft_engine::studio5::motion::codec::anim::{Encoder, Kind};
use rattlecraft_engine::studio5::motion::time::{FrameRate, SECOND};
use rattlecraft_engine::studio5::print::ipp::{Message, Value};
use rattlecraft_engine::studio5::print::layout::{Art, Info, tiles};
use rattlecraft_engine::studio5::print::marks::{Bars, PageText};
use rattlecraft_engine::studio5::print::setup::{Orientation, PageSetup};
use rattlecraft_engine::studio5::project::container::{read_trailer, write_trailer};
use rattlecraft_engine::studio5::psd::bytes::{Put, Reader};
use rattlecraft_engine::studio5::psd::codec::{Compression, decode_with_code, encode_with_code, row_bytes};
use rattlecraft_engine::studio5::shader::render::{Inputs, compile, from_surface, render, to_surface};
use rattlecraft_engine::studio5::{Chunk, SaveRequest, zip};

const VECTORS: &str = include_str!("../../verification/vectors.tsv");

/// A repeatable sequence of numbers (xorshift).
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number from 0 to `limit`.
    fn to(&mut self, limit: u64) -> u64 {
        self.next() % (limit + 1)
    }
}

fn blend(mode: BlendMode, a: &[u64]) -> Option<u64> {
    Some(blend_channel(mode, a[0] as u8, a[1] as u8) as u64)
}

/// The frame rate of a definition with drop-frame timecode: 29.97 or 59.94 frames per second.
fn drop_rate(name: &str) -> FrameRate {
    if name.contains("60") { FrameRate::new(60_000, 1001).unwrap() } else { FrameRate::NTSC }
}

/// The number of the timecode of a frame, as if the timecode left out no number.
fn label(rate: FrameRate, frame: u64) -> u64 {
    let text = rate.timecode(frame as i64, true);
    let p: Vec<u64> = text.split([':', ';']).map(|f| f.parse().unwrap()).collect();
    ((p[0] * 60 + p[1]) * 60 + p[2]) * rate.nominal() as u64 + p[3]
}

/// The frame of a timecode number. `None` for a timecode that does not exist.
fn frame_of(rate: FrameRate, label: u64) -> Option<u64> {
    let fps = rate.nominal() as u64;
    let s = label / fps;
    let text = format!("{:02}:{:02}:{:02};{:02}", s / 3600, s / 60 % 60, s % 60, label % fps);
    rate.parse_timecode(&text, true).ok().map(|f| f as u64)
}

/// The engine value of a definition. `None` means that the definition has no value there.
fn engine(name: &str, a: &[u64]) -> Option<u64> {
    let b = |i: usize| a[i] as u8;
    let n = |i: usize| a[i] as u32;
    Some(match name {
        "Geom.TILE_SIZE" => TILE_SIZE as u64,
        "Geom.min_n" => min_u32(n(0), n(1)) as u64,
        "Geom.max_n" => max_u32(n(0), n(1)) as u64,
        "Geom.clamp_n" => clamp_u32(n(0), n(1), n(2)) as u64,
        "Color.lerp_u8" => lerp_u8(b(0), b(1), b(2)) as u64,
        "Color.luma_u8" => luma_u8(b(0), b(1), b(2)) as u64,
        "Color.blend_multiply" => return blend(BlendMode::Multiply, a),
        "Color.blend_screen" => return blend(BlendMode::Screen, a),
        "Color.blend_diff" => return blend(BlendMode::Difference, a),
        "Color.blend_linear_dodge" => return blend(BlendMode::LinearDodge, a),
        "Color.blend_linear_burn" => return blend(BlendMode::LinearBurn, a),
        "Color.blend_negation" => return blend(BlendMode::Negation, a),
        "StudioV5Color.blend_exclusion" => return blend(BlendMode::Exclusion, a),
        "Raster.MAX_DIM" => MAX_DIM as u64,
        "Raster.rgba_index" => rgba_index(n(0), n(1), n(2)) as u64,
        "Algo.clamp_u8" => clamp_u8_u32(n(0)) as u64,
        "Algo.invert_u8" => apply_invert_pixel(Rgba8::new(b(0), 0, 0, 255)).r as u64,
        // A gray pixel has its own value as luma, because the three weights have the sum 256.
        "Algo.threshold_u8" => apply_threshold_pixel(Rgba8::new(b(0), b(0), b(0), 255), b(1)).r as u64,
        "Algo.posterize_u8" => apply_posterize_ch(b(0), b(1)) as u64,
        "Format.bmp_row_stride" => bmp_row_stride(n(0)) as u64,
        "ProParity.solarize_u8" => solarize_channel(b(0), b(1)) as u64,
        "StudioV5Raster.meet_len" => {
            // Two rectangles with the height 1. An empty result has the width 0.
            intersect_rect(Rect::new(n(0), 0, n(1), 1), Rect::new(n(2), 0, n(3), 1)).w as u64
        }
        "StudioV5Color.mix_color" => {
            let (c, d) = (Rgba8::new(b(0), b(0), b(0), b(2)), Rgba8::new(b(1), b(1), b(1), b(3)));
            // The definition divides by the sum of the two weights. The engine then gives a
            // transparent color, or one of the two colors at the ends.
            if a[2] * (255 - a[4]) + a[3] * a[4] == 0 {
                return None;
            }
            mix(c, d, b(4)).r as u64
        }
        "StudioV5Time.df_label" | "StudioV5Time.df60_label" => label(drop_rate(name), a[0]),
        "StudioV5Time.df_frame" | "StudioV5Time.df60_frame" => return frame_of(drop_rate(name), a[0]),
        _ => panic!("{name} has no engine function in this test"),
    })
}

/// Definitions in all nine old files and in StudioV5Raster, StudioV5Color, StudioV5Time.
#[test]
fn vectors_agree_with_the_engine() {
    let (mut samples, mut tables) = (0, 0);
    for line in VECTORS.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let field: Vec<&str> = line.split('\t').collect();
        let name = field[0];
        if let Some(axes) = field[1].strip_prefix("table ") {
            let axes: Vec<(u64, u64)> =
                axes.split(' ').map(|a| a.split_once('/').unwrap()).map(|(l, s)| (l.parse().unwrap(), s.parse().unwrap())).collect();
            let (mut point, mut count, mut hash) = (vec![0; axes.len()], 0u64, 0xCBF2_9CE4_8422_2325u64);
            loop {
                hash = (hash ^ engine(name, &point).unwrap_or(u64::MAX)).wrapping_mul(0x100_0000_01B3);
                count += 1;
                // The last argument changes first.
                let Some(i) = (0..axes.len()).rev().find(|&i| point[i] + axes[i].1 <= axes[i].0) else { break };
                point[i] += axes[i].1;
                point[i + 1..].fill(0);
            }
            assert_eq!(count, field[2].parse::<u64>().unwrap(), "{name}");
            assert_eq!(hash, field[3].parse::<u64>().unwrap(), "{name}: a value of the table is different");
            tables += count;
        } else {
            let a: Vec<u64> = field[1].split_whitespace().map(|v| v.parse().unwrap()).collect();
            if name == "Geom.clamp_n" && a[1] > a[2] {
                continue; // The theorems need lo <= hi. Without it, the engine gives `hi`.
            }
            let value = engine(name, &a);
            if name.ends_with("_frame") && value.is_none() {
                // The first numbers of a minute do not exist, but each tenth minute has them.
                let fps = drop_rate(name).nominal() as u64;
                assert!(a[0] % (fps * 60) < fps / 15 && a[0] % (fps * 600) >= fps * 60, "{name} {a:?}");
                continue;
            }
            assert_eq!(value, Some(field[2].parse().unwrap()), "{name} {a:?}");
            samples += 1;
        }
    }
    assert!(samples > 400 && tables > 500_000, "{samples} {tables}");
}

/// clamp_keeps_value, clamp_idempotent, clamp_keeps_order
#[test]
fn clamp_theorems() {
    for lo in 0..12u32 {
        for hi in lo..12 {
            let mut last = 0;
            for v in 0..14 {
                let c = clamp_u32(v, lo, hi);
                assert!(lo <= c && c <= hi && c >= last);
                assert_eq!(clamp_u32(c, lo, hi), c);
                assert!(v < lo || v > hi || c == v);
                last = c;
            }
        }
    }
}

/// tile_count_256, tile_exists, tile_contains_pixel, tile_is_unique, tile_not_empty,
/// tiles_touch, last_tile_ends_at_edge
#[test]
fn tiles_cover_each_pixel_one_time() {
    for dim in (1..=1100).chain([4095, 4096, 4097, MAX_DIM - 1, MAX_DIM]) {
        let count = tiles_needed(dim);
        assert_eq!(count, (dim + 255) / 256);
        let mut next = 0;
        for tile in 0..count {
            let (start, end) = (tile * TILE_SIZE, min_u32((tile + 1) * TILE_SIZE, dim));
            assert_eq!(start, next, "tile {tile} of {dim} starts at the end of the tile before it");
            assert!(start < end && end - start <= TILE_SIZE);
            for x in start..end {
                assert_eq!(tile_of_pixel(x, 0).tx, tile);
                assert_eq!(tile_of_pixel(0, x).ty, tile);
            }
            next = end;
        }
        assert_eq!(next, dim, "the last tile ends at the edge");
    }
    assert_eq!(tiles_needed(0), 0);
}

/// region_tiles_cover, pixel_index_one_to_one, rows_are_separate, region_index_in_bounds
#[test]
fn region_and_pixel_indices() {
    let mut numbers = Numbers(1);
    for _ in 0..20_000 {
        let (x, w) = (numbers.to(16_000) as u32, 1 + numbers.to(383) as u32);
        let p = x + numbers.to(w as u64 - 1) as u32;
        let (first, last) = (tile_of_pixel(x, 0).tx, tile_of_pixel(x + w - 1, 0).tx);
        assert!((first..=last).contains(&tile_of_pixel(p, 0).tx));
    }
    let (w, h) = (13u32, 7u32);
    let mut used = vec![false; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = rgba_index(w, x, y);
            for channel in &mut used[i..i + 4] {
                assert!(!*channel, "two pixels use one byte");
                *channel = true;
            }
        }
        assert!(rgba_index(w, w - 1, y) + 4 <= rgba_index(w, 0, y + 1));
    }
    assert!(used.iter().all(|u| *u));

    let mut surface = Surface::new(w, h, Rgba8::black());
    for y in 0..h {
        for x in 0..w {
            surface.set_pixel(x, y, Rgba8::new(x as u8, y as u8, 9, 255));
        }
    }
    for y in 0..h {
        for x in 0..w {
            for rh in 1..=h - y {
                for rw in 1..=w - x {
                    let part = surface.crop(Rect::new(x, y, rw, rh));
                    assert_eq!((part.w, part.h), (rw, rh));
                    for v in 0..rh {
                        for u in 0..rw {
                            let source = rgba_index(w, x + u, y + v);
                            assert!(source + 4 <= surface.data.len());
                            assert_eq!(part.get_pixel(u, v), surface.get_pixel(x + u, y + v));
                        }
                    }
                }
            }
        }
    }
}

/// meet_is_inside, meet_is_symmetric, meet_covers_common
#[test]
fn intersection_has_exactly_the_common_pixels() {
    for a in 0..6 {
        for m in 0..6 {
            for b in 0..6 {
                for n in 0..6 {
                    let (p, q) = (Rect::new(a, 0, m, 1), Rect::new(b, 0, n, 1));
                    let r = intersect_rect(p, q);
                    let s = intersect_rect(q, p);
                    assert_eq!((r.x, r.w), (s.x, s.w));
                    for x in 0..14 {
                        let both = a <= x && x < a + m && b <= x && x < b + n;
                        assert_eq!(both, r.x <= x && x < r.x + r.w, "{p:?} {q:?} {x}");
                    }
                }
            }
        }
    }
}

/// center_anchor_inside, center_anchor_margins
#[test]
fn center_anchor_keeps_the_margins_equal() {
    let middle = Anchor { ax: 1, ay: 1 };
    for old in 1..60u32 {
        for new in old..90 {
            let p = canvas_resize_offset(old, old, new, new, middle);
            assert_eq!(p.x, p.y);
            let left = p.x as u32;
            assert!(left + old <= new);
            let right = new - (left + old);
            assert!(left <= right && right <= left + 1);
        }
    }
}

/// export_100_keeps_size, export_200_has_no_limit
#[test]
fn export_scale_gives_the_expected_size() {
    let none = serde_json::Value::Null;
    for (w, h) in [(1, 1), (37, 21), (64, 5)] {
        let session = StudioSession::new_blank("scale", w, h, Rgba8::white());
        for (pct, factor) in [(100, 1), (200, 2)] {
            let bytes = session.encode_document(&SaveRequest { ext: "bmp", quality: 90, scale_pct: pct, params: &none });
            let bytes = bytes.unwrap();
            let side = |at: usize| i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()).unsigned_abs();
            assert_eq!((side(18), side(22)), (w * factor, h * factor));
        }
    }
    // Twice the largest document side is the limit in `encode_document`.
    assert_eq!(MAX_DIM * 2, 32768);
}

/// mix_at_0, mix_at_255, mix_equal_colors, mix_only_first, mix_only_second, mix_lower,
/// mix_upper, mix_fits_u8, mix_weights_limit, mix_sum_fits_u32
#[test]
fn mix_stays_between_the_two_colors() {
    let mut numbers = Numbers(2);
    let levels = [0u8, 1, 2, 64, 127, 128, 254, 255];
    let check = |x: u8, y: u8, aa: u8, ba: u8, t: u8| {
        let (a, b) = (Rgba8::new(x, x, y, aa), Rgba8::new(y, x, x, ba));
        let c = mix(a, b, t);
        if t == 0 {
            assert_eq!(c, a);
        } else if t == 255 && a != b {
            assert_eq!(c, b);
        }
        let (wa, wb) = (aa as u32 * (255 - t as u32), ba as u32 * t as u32);
        assert!(wa + wb <= 65_025, "a weight needs 16 bits, so the sum fits in 32 bits");
        if wa + wb > 0 || a == b {
            assert!(x.min(y) <= c.r && c.r <= x.max(y), "{a:?} {b:?} {t}");
            assert_eq!(c.g, x, "equal channels stay equal");
            if t != 0 && t != 255 && wb == 0 {
                assert_eq!((c.r, c.b), (a.r, a.b), "only the first color is visible");
            }
            if t != 0 && t != 255 && wa == 0 {
                assert_eq!((c.r, c.b), (b.r, b.b), "only the second color is visible");
            }
        }
        assert!(aa.min(ba) <= c.a && c.a <= aa.max(ba));
    };
    for x in levels {
        for y in levels {
            for aa in levels {
                for ba in levels {
                    for t in levels {
                        check(x, y, aa, ba, t);
                    }
                }
            }
        }
    }
    for _ in 0..200_000 {
        let v = numbers.next().to_le_bytes();
        check(v[0], v[1], v[2], v[3], v[4]);
    }
}

/// lerp_lower, lerp_upper
#[test]
fn lerp_stays_between_the_two_values() {
    for d in 0..=255u8 {
        for s in 0..=255u8 {
            for a in (0..=255u8).step_by(15) {
                let v = lerp_u8(d, s, a);
                assert!(d.min(s) <= v && v <= d.max(s), "{d} {s} {a}");
            }
        }
    }
}

/// screen_stays_above_zero, hard_light_stays_above_zero, hard_light_dark_fits_u8,
/// exclusion_stays_above_zero, exclusion_fits_u8
///
/// A test build stops at an unsigned subtraction below zero. So this test shows that the
/// formulas never go below zero.
#[test]
fn blend_formulas_do_not_go_below_zero() {
    for mode in (0..=33).map(BlendMode::from_u8) {
        for d in 0..=255u8 {
            for s in 0..=255u8 {
                std::hint::black_box(blend_channel(mode, d, s));
            }
        }
    }
    let exclusion = |d: u8, s: u8| blend_channel(BlendMode::Exclusion, d, s);
    let hard_light = |d: u8, s: u8| blend_channel(BlendMode::HardLight, d, s);
    for v in 0..=255u8 {
        assert_eq!((exclusion(v, 0), exclusion(v, 255)), (v, 255 - v));
        assert_eq!((hard_light(v, 0), hard_light(v, 255)), (0, 255));
    }
}

/// soft_light_dark_stays_above_zero, soft_light_curve_limit, soft_light_curve_above_input,
/// soft_light_product_fits_u32, soft_light_bright_fits_u8, soft_light_removed_fits
#[test]
fn soft_light_agrees_with_the_real_formula() {
    for d in 0..=255u8 {
        for s in 0..=255u8 {
            let (b, c) = (d as f64 / 255.0, s as f64 / 255.0);
            let curve = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
            let real = if c <= 0.5 { b - (1.0 - 2.0 * c) * b * (1.0 - b) } else { b + (2.0 * c - 1.0) * (curve - b) };
            let got = blend_channel(BlendMode::SoftLight, d, s) as f64;
            assert!((got - real * 255.0).abs() < 0.51, "{d} {s}: {got} and {}", real * 255.0);
        }
    }
}

/// cube_table_limit
#[test]
fn a_color_cube_has_2_to_256_points() {
    for size in ["0", "1", "257", "4194304", "18446744073709551615"] {
        assert!(Lut3D::parse_cube(&format!("LUT_3D_SIZE {size}\n0 0 0\n")).is_err(), "{size}");
    }
}

/// load_id_stays_below_limit, repaired_id_is_new, repaired_ids_leave_room
#[test]
fn a_file_with_bad_layer_ids_gives_new_ids() {
    let mut doc = Document::new(2, 2, Rgba8::white());
    for id in [u32::MAX, 5, 5, 0, u32::MAX - (1 << 20), 7] {
        let mut layer = Layer::new_raster(0, b"x", 1, 1, Rgba8::black());
        layer.id = id;
        doc.layers.push(layer);
    }
    let mut loaded = decode_rcraft(&encode_rcraft(&doc)).unwrap();
    loaded.add_layer(Layer::new_raster(0, b"y", 1, 1, Rgba8::black()));
    let mut ids: Vec<u32> = loaded.layers.iter().map(|l| l.id).collect();
    assert_eq!((ids[0], ids[2], ids[6]), (1, 5, 7), "good ids do not change");
    assert!(ids.iter().all(|id| *id < loaded.next_layer_id));
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 8);
}

/// posterize_needs_no_limit, stretch_needs_no_limit, stretch_black, stretch_white
#[test]
fn posterize_and_stretch_ends() {
    for levels in 0..=255u8 {
        assert_eq!(apply_posterize_ch(0, levels), 0);
        assert_eq!(apply_posterize_ch(255, levels), 255, "white stays white with {levels} levels");
    }
    for lo in 0..=255u8 {
        for hi in lo.saturating_add(1)..=255 {
            if lo < hi {
                assert_eq!((stretch_channel_u8(lo, lo, hi), stretch_channel_u8(hi, lo, hi)), (0, 255));
            }
        }
    }
}

/// A document whose size gives the number of the state.
fn numbered(k: u32) -> Document {
    Document::new(k + 1, 1, Rgba8::white())
}

/// undo_limit, undo_push_length, undo_newest_is_last, undo_full_push_moves, undo_push_keeps,
/// undo_keeps_order, undo_has_newest, undo_has_only_newest
#[test]
fn undo_stacks_keep_the_newest_states_in_order() {
    for limit in [4usize, 5, 9] {
        let mut stack = HistoryStack::new(numbered(0), limit);
        for pushes in 1..=30u32 {
            stack.push_snapshot();
            stack.doc = numbered(pushes);
            let expected: Vec<u32> = (pushes.saturating_sub(limit as u32)..pushes).collect();
            let found: Vec<u32> = stack.past.iter().map(|d| d.w - 1).collect();
            assert_eq!(found, expected, "limit {limit}, {pushes} pushes");
        }
    }
    // The session has its own limit. It is the number of states after many steps.
    let after = |pushes: u32| {
        let mut session = StudioSession::new_blank("undo", 1, 1, Rgba8::white());
        for step in 1..=pushes {
            session.push_history(format!("step {step}"));
            session.doc = numbered(step);
        }
        session
    };
    let limit = after(300).past.len() as u32;
    assert!((1..300).contains(&limit), "the session keeps {limit} states");
    for pushes in [1, 2, limit - 1, limit, limit + 1, 2 * limit + 3, 300] {
        let mut session = after(pushes);
        let mut found = Vec::new();
        while session.undo() {
            found.push(session.doc.w - 1);
        }
        found.reverse();
        let expected: Vec<u32> = (pushes.saturating_sub(limit)..pushes).collect();
        assert_eq!(found, expected, "limit {limit}, {pushes} pushes");
        while session.redo() {}
        assert_eq!(session.doc.w, pushes + 1, "redo gives the newest state again");
    }
}

/// jump_reaches_target, jump_keeps_all_states, labels_after_push
#[test]
fn history_jump_keeps_all_states() {
    let mut session = StudioSession::new_blank("jump", 1, 1, Rgba8::white());
    for pushes in 1..=40u32 {
        session.push_history(format!("step {pushes}"));
        session.doc = numbered(pushes);
        assert_eq!(session.history_labels.len(), session.past.len() + 1);
    }
    let states = session.past.len() + session.future.len();
    let mut numbers = Numbers(3);
    for _ in 0..300 {
        let target = numbers.to(states as u64) as usize;
        assert!(session.jump_to_history(target));
        assert_eq!(session.past.len(), target);
        assert_eq!(session.past.len() + session.future.len(), states);
        assert_eq!(session.doc.w as usize, 40 - states + target + 1, "the state at {target}");
    }
}

/// layer_insert_keeps_rule, layer_ids_increase, load_keeps_ids_free
#[test]
fn layer_ids_stay_unique() {
    let mut numbers = Numbers(4);
    let mut doc = Document::new(2, 2, Rgba8::white());
    let mut newest = doc.layers[0].id;
    for step in 0..300 {
        if step % 3 == 2 && doc.layers.len() > 1 {
            doc.layers.remove(numbers.to(doc.layers.len() as u64 - 1) as usize);
        } else {
            let at = doc.add_layer(Layer::new_raster(0, b"x", 1, 1, Rgba8::black()));
            assert!(doc.layers[at].id > newest, "a new id is larger than all ids before it");
            newest = doc.layers[at].id;
        }
        assert!(doc.layers.iter().all(|l| l.id < doc.next_layer_id));
        let mut ids: Vec<u32> = doc.layers.iter().map(|l| l.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), doc.layers.len());
    }
    let mut loaded = decode_rcraft(&encode_rcraft(&doc)).unwrap();
    assert!(loaded.layers.iter().all(|l| l.id < loaded.next_layer_id));
    let at = loaded.add_layer(Layer::new_raster(0, b"y", 1, 1, Rgba8::black()));
    let id = loaded.layers[at].id;
    assert_eq!(loaded.layers.iter().filter(|l| l.id == id).count(), 1);
}

/// path_component_source, path_pop_below_root, path_pop_at_root, path_balance
#[test]
fn confined_paths_stay_below_the_root() {
    let root = std::env::temp_dir().join(format!("rattlecraft-verification-{}", std::process::id()));
    std::fs::create_dir_all(root.join("a/a/a")).unwrap();
    let io = IoPolicy::confined(&root, &root).unwrap();
    // All lists of up to six components. `a` is a directory in the first three levels.
    for length in 0..=6u32 {
        for code in 0..3u32.pow(length) {
            let parts: Vec<&str> = (0..length).map(|i| ["a", "..", "."][(code / 3u32.pow(i) % 3) as usize]).collect();
            // The depth below the root. `None` after a step above the root.
            let depth = parts.iter().try_fold(0i32, |d, p| match *p {
                "a" => Some(d + 1),
                ".." if d == 0 => None,
                ".." => Some(d - 1),
                _ => Some(d),
            });
            let path = root.join(parts.join("/"));
            for found in [io.resolve_write(&path), io.resolve_read(&path)] {
                match found {
                    Ok(p) => assert!(p.starts_with(io.write_root().unwrap()), "{parts:?} gives {p:?}"),
                    Err(e) => {
                        let deep = parts.iter().scan(0i32, |d, p| {
                            *d += match *p {
                                "a" => 1,
                                ".." => -1,
                                _ => 0,
                            };
                            Some(*d)
                        });
                        let missing = deep.max().unwrap_or(0) > 3;
                        assert!(depth.is_none() || missing, "{parts:?}: {e}");
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// dib_stride_fits, dib_stride_is_least, dib_stride_24, bmp_size_fits_u32
#[test]
fn bmp_rows_and_sizes() {
    for w in 0..=MAX_DIM {
        let stride = bmp_row_stride(w);
        assert_eq!(stride, (w * 24).div_ceil(32) * 4);
        assert!(stride >= w * 3 && stride < w * 3 + 4 && stride % 4 == 0);
    }
    assert!(54 + bmp_row_stride(MAX_DIM) as u64 * MAX_DIM as u64 <= u32::MAX as u64);
    for (w, h) in [(1, 1), (2, 3), (3, 2), (4, 5), (257, 3)] {
        let bytes = encode_bmp24(&Surface::new(w, h, Rgba8::white()));
        assert_eq!(bytes.len() as u32, 54 + bmp_row_stride(w) * h);
        assert_eq!(u32::from_le_bytes(bytes[2..6].try_into().unwrap()) as usize, bytes.len());
    }
}

/// png_data_fits
#[test]
fn png_data_length() {
    let stored = |w: u64, h: u64| {
        let raw = h * (1 + 4 * w);
        2 + raw + 5 * raw.div_ceil(65535) + 4
    };
    assert!(stored(MAX_DIM as u64, MAX_DIM as u64) <= 2_147_483_647);
    for (w, h) in [(1, 1), (7, 3), (300, 55), (128, 200)] {
        let bytes = encode_png_rgba(&Surface::new(w, h, Rgba8::white()));
        let at = bytes.windows(4).position(|b| b == b"IDAT").unwrap();
        let length = u32::from_be_bytes(bytes[at - 4..at].try_into().unwrap()) as u64;
        assert_eq!(length, stored(w as u64, h as u64), "{w} x {h}");
        assert_eq!(bytes.len() as u64, 8 + 25 + (12 + length) + 12);
    }
}

/// packbits_full_packet, packbits_packet_and_run, packbits_last_packet, packbits_run,
/// packbits_fits_u16
#[test]
fn packbits_rows_stay_below_the_limit() {
    let mut numbers = Numbers(5);
    let mut largest = 0.0f64;
    let mut check = |row: &[u8]| {
        let mut packed = Vec::new();
        packbits_encode_row(row, 0, row.len(), &mut packed);
        let limit = row.len() + row.len().div_ceil(128);
        assert!(packed.len() <= limit, "{} bytes give {}", row.len(), packed.len());
        assert_eq!(packbits_decode(&packed, 0, packed.len(), row.len()), row);
        largest = largest.max(packed.len() as f64 / limit.max(1) as f64);
    };
    // All rows with up to nine bytes from two values.
    for length in 0..=9u32 {
        for code in 0..2u32.pow(length) {
            check(&(0..length).map(|i| (code >> i & 1) as u8).collect::<Vec<_>>());
        }
    }
    for round in 0..3000 {
        let length = numbers.to(700) as usize;
        let values = [1, 2, 3, 255][round % 4];
        let mut row: Vec<u8> = Vec::new();
        while row.len() < length {
            let run = 1 + numbers.to([0, 2, 4, 200][round / 4 % 4]) as usize;
            row.extend(std::iter::repeat_n(numbers.to(values) as u8, run));
        }
        row.truncate(length);
        check(&row);
    }
    check(&(0..65026u32).map(|i| (i * 7) as u8).collect::<Vec<_>>());
    assert_eq!(largest, 1.0, "a row without runs needs exactly the limit");
    assert!(65026 + 65026usize.div_ceil(128) <= 65535 && 65027 + 65027usize.div_ceil(128) > 65535);
}

/// pad4_range, psd_channel_fits_u32
#[test]
fn psd_layer_names_have_padding() {
    for length in 0..9usize {
        let mut doc = Document::new(3, 2, Rgba8::white());
        doc.layers[0].name = b"abcdefgh"[..length].to_vec();
        let bytes = encode_psd(&doc);
        let at = bytes.windows(4).position(|b| b == b"8BIM").unwrap();
        assert!(at > 0, "the file has a layer record");
        // The name has one length byte. The padding gives a multiple of 4.
        let padded = (1 + length).div_ceil(4) * 4;
        assert!(padded > length && padded < length + 5);
        let mut name = vec![length as u8];
        name.extend_from_slice(&b"abcdefgh"[..length]);
        name.resize(padded, 0);
        assert!(bytes.windows(padded).any(|b| b == name), "a name of {length} bytes uses {padded} bytes");
    }
    assert!(2 + 30_000u64 * 2 + 30_000 * 65_535 <= u32::MAX as u64);
}

/// zip_file_adds, zip_end_is_found, zip_end_is_inside
#[test]
fn zip_sizes_and_end_record() {
    let names = ["a", "folder/file.txt", "x.bin"];
    let bodies: [&[u8]; 3] = [b"", b"hello", &[7; 300]];
    let mut entries = Vec::new();
    let mut size = 22;
    assert_eq!(zip::write(&entries).unwrap().len(), size);
    for (name, body) in names.iter().zip(bodies) {
        entries.push((*name, body, true));
        size += (30 + name.len() + body.len()) + (46 + name.len());
        assert_eq!(zip::write(&entries).unwrap().len(), size);
    }
    let archive = zip::write(&entries).unwrap();
    for comment in [0usize, 1, 21, 22, 300, 65_534, 65_535] {
        let mut bytes = archive.clone();
        let at = bytes.len() - 2;
        bytes[at..].copy_from_slice(&(comment as u16).to_le_bytes());
        bytes.resize(bytes.len() + comment, b'c');
        let found = zip::read(&bytes).unwrap_or_else(|e| panic!("comment of {comment} bytes: {e}"));
        assert_eq!(found.len(), 3);
        assert!(found.iter().zip(names).zip(bodies).all(|((f, n), b)| f.name == n && f.data == b));
    }
    // A file that is shorter than the end record gives an error, not a stop of the program.
    for length in 0..22 {
        assert!(zip::read(&archive[..length]).is_err());
    }
}

/// frame_round_trip, frame_start_is_first, frame_start_has_no_drift, frame_start_keeps_order,
/// frame_durations_add, ntsc_ticks_are_exact, film_ticks_are_exact
#[test]
fn frame_times_are_exact() {
    let mut numbers = Numbers(6);
    let fractions = [(24_000, 1001), (30_000, 1001), (60_000, 1001), (120_000, 1001), (25, 1), (1, 1), (120, 1), (999, 11), (12_345, 678)];
    for (n, d) in fractions {
        let rate = FrameRate::new(n, d).unwrap();
        let (num, den) = (rate.num() as i128, SECOND as i128 * rate.den() as i128);
        let check = |n: i64| {
            let (start, next) = (rate.frame_start(n), rate.frame_start(n + 1));
            assert_eq!(rate.frame_at(start), n);
            assert!(n == 0 || rate.frame_at(start - 1) < n);
            assert!(start <= next && rate.frame_at(next - 1) == n, "frame {n} lasts until the next frame");
            let (exact, real) = (n as i128 * den, start as i128 * num);
            assert!(exact <= real && real < exact + num, "frame {n} starts less than one tick late");
        };
        (0..3000).for_each(check);
        (0..3000).for_each(|_| check(numbers.to(1 << 32) as i64));
        let sum: i64 = (0..1000).map(|n| rate.frame_start(n + 1) - rate.frame_start(n)).sum();
        assert_eq!(sum, rate.frame_start(1000));
    }
    for n in (0..200_000).step_by(7) {
        assert_eq!(FrameRate::NTSC.frame_start(n), n * 23_543_520);
        assert_eq!(FrameRate::NTSC_FILM.frame_start(n), n * 29_429_400);
    }
}

/// df_label_tens, df_label_minutes, df_round_trip, df_label_is_valid, df_label_increases,
/// df_inverse_in_minute, df_inverse_in_tenth, df_one_hour, df_one_day, df60_round_trip,
/// df60_label_is_valid, clock_round_trip
#[test]
fn each_frame_has_its_own_drop_frame_timecode() {
    for rate in [drop_rate("df"), drop_rate("df60")] {
        let fps = rate.nominal() as u64;
        let (skip, minute, tenth) = (fps / 15, fps * 60, fps * 600);
        let block = tenth - 9 * skip;
        let day = 2_589_408 * (fps / 30);
        for range in [0..2 * block + 100, day - 2000..day + 2000] {
            let mut last = None;
            for f in range {
                let n = label(rate, f);
                assert!(last < Some(n), "the numbers increase at frame {f}");
                last = Some(n);
                assert_eq!(n / tenth, f / block);
                assert_eq!(n / minute, 10 * (f / block) + (f % block).saturating_sub(skip) / (minute - skip));
                assert!(n % minute >= skip || n % tenth < minute, "frame {f} has a number that does not exist");
                assert_eq!(frame_of(rate, n), Some(f));
            }
        }
        for n in 0..2 * tenth + 100 {
            let exists = n % minute >= skip || n % tenth < minute;
            assert_eq!(frame_of(rate, n).map(|f| label(rate, f)), exists.then_some(n));
        }
        assert_eq!(label(rate, day / 24), fps * 3600, "one hour");
        assert_eq!(label(rate, day), fps * 86_400, "one day");
    }
    let whole = FrameRate::new(25, 1).unwrap();
    for s in (0..200_000).step_by(11) {
        assert_eq!(label(whole, s * 25), s * 25);
    }
}

/// apng_starts_at_zero, apng_data_follows_control, apng_control_follows_data, apng_number_count
#[test]
fn an_animated_png_file_has_all_sequence_numbers() {
    for frames in 1..=7u32 {
        let mut encoder = Encoder::new(Kind::Apng, 0);
        for k in 0..frames {
            // Two equal frames become one frame, so each frame has its own color.
            encoder.push(Surface::new(5, 4, Rgba8::new(30 * k as u8, 9, 9, 255)), SECOND / 10).unwrap();
        }
        let bytes = encoder.finish().unwrap();
        let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
        let (mut at, mut found) = (8, Vec::new());
        while at < bytes.len() {
            let kind = &bytes[at + 4..at + 8];
            if kind == b"fcTL" || kind == b"fdAT" {
                found.push((kind == b"fcTL", word(at + 8)));
            }
            at += 12 + word(at) as usize;
        }
        // The data of the first frame has no number, because a normal PNG reader shows this frame.
        let expected: Vec<(bool, u32)> =
            (0..frames).flat_map(|k| [(true, (2 * k).saturating_sub(1)), (false, 2 * k)]).filter(|e| *e != (false, 0)).collect();
        assert_eq!(found, expected, "{frames} frames");
        assert_eq!(found.len() as u32, 2 * frames - 1);
    }
}

/// wav_frames_round_trip, wav_padding_is_even, wav_size_fits_u32, wav_limit_is_exact
#[test]
fn wav_sizes_agree_with_the_file() {
    for channels in [1u16, 2, 6] {
        for format in [Format::I16, Format::I24, Format::F32] {
            for frames in 0..9usize {
                let bytes = write_wav(&vec![0.25; frames * channels as usize], 48_000, channels, format, false).unwrap();
                let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
                let (block, size) = (u16::from_le_bytes([bytes[32], bytes[33]]) as usize, word(42) as usize);
                assert_eq!((size / block, size % block, bytes.len() % 2), (frames, 0, 0));
                assert_eq!((word(4) as usize, riff_size(38, size)), (bytes.len() - 8, Some(word(4))));
            }
        }
    }
    assert_eq!(riff_size(38, 4_294_967_256), Some(u32::MAX - 1));
    assert_eq!(riff_size(38, 4_294_967_257), None);
}

/// chunk_ends_inside, chunk_check_is_exact, chunk_walk_advances, chunk_count_limit
#[test]
fn the_blocks_of_a_project_end_inside_the_file() {
    let blocks = [("empty", Vec::new()), ("folder/name", vec![5; 1000]), ("bytes", (0..200).collect())].map(|(n, d)| Chunk::new(n, d));
    let start = 9;
    let mut bytes = vec![1; start];
    write_trailer(&mut bytes, &blocks);
    let read = |bytes: &[u8]| {
        let mut warnings = Vec::new();
        (read_trailer(bytes, start, &mut warnings), warnings)
    };
    assert_eq!(read(&bytes), (blocks.to_vec(), Vec::new()));
    // A file that ends too early gives only complete blocks, and a message.
    for length in start + 1..bytes.len() {
        let (found, warnings) = read(&bytes[..length]);
        assert!(blocks.starts_with(&found) && !warnings.is_empty(), "{length} bytes");
    }
    // The reader stops for each wrong byte, and never gives a changed block without a message.
    for at in start..bytes.len() {
        for change in [1, 0x80, 0xFF] {
            let mut wrong = bytes.clone();
            wrong[at] ^= change;
            let (found, warnings) = read(&wrong);
            assert!(found.len() <= bytes.len() / 32 && (found == blocks || !warnings.is_empty()), "byte {at}");
        }
    }
    // A file with many starts of blocks, but without a valid block.
    let mut wrong = bytes[..start + 32].to_vec();
    wrong.extend(b"CHNK".repeat(20_000));
    assert_eq!(read(&wrong).0, []);
}

/// packed_row_fits, packbits_u16_limit_is_exact, psb_needs_u64
#[test]
fn psd_rows_and_lengths() {
    for bits in (0..5000).chain([299_999, 300_000]) {
        let bytes = row_bytes(bits, 1);
        assert!(bits <= bytes * 8 && bytes * 8 < bits + 8);
    }
    // A row without equal neighbors needs one more byte for each 128 bytes.
    for (length, wide, method) in [(65_026, false, 1), (65_027, false, 0), (65_027, true, 1), (30_000 * 4, false, 0), (30_000 * 4, true, 1)] {
        let row: Vec<u8> = (0..length as u32).map(|i| (i * 7) as u8).collect();
        let data = encode_with_code(Compression::Rle, &row, length, 1, 8, wide);
        assert_eq!(u16::from_be_bytes([data[0], data[1]]), method, "{length} bytes, wide: {wide}");
        assert_eq!(decode_with_code(&data, length, 1, 8, wide).unwrap(), row);
    }
    // The largest channel of a PSB file has a length with 8 bytes. A reader without this data gives an error.
    let channel = 300_000u64 * 300_000;
    assert!(channel > u32::MAX as u64);
    let mut data = Vec::new();
    data.length(channel as usize, true);
    assert_eq!(data, channel.to_be_bytes());
    assert!(Reader::new(&data).length(true).is_err());
    data.clear();
    data.length(3, true);
    data.put(&[7; 3]);
    let mut reader = Reader::new(&data);
    assert_eq!((reader.length(true), reader.rest()), (Ok(3), &[7u8; 3][..]));
}

/// ipp_attribute_ends_inside, ipp_walk_advances
#[test]
fn the_attributes_of_an_ipp_message_end_inside_the_message() {
    let message = Message::request(0x000B, 7)
        .with("printer-uri", Value::Text(0x45, "ipp://printer.example/ipp".into()))
        .with("copies", Value::Integer(2))
        .group(2)
        .with_all("sides", vec![Value::keyword("one-sided"), Value::keyword("two-sided-long-edge")]);
    let bytes = message.encode();
    assert_eq!(Message::decode(&bytes).unwrap(), (message.clone(), bytes.len()));
    let document = [&bytes[..], b"%PDF"].concat();
    assert_eq!(Message::decode(&document).unwrap(), (message, bytes.len()), "the document follows the message");
    for length in 0..bytes.len() {
        assert!(Message::decode(&bytes[..length]).is_err(), "{length} bytes");
    }
    // All wrong values of each byte, also of the lengths.
    for at in 0..bytes.len() {
        for value in 0..=255 {
            let mut wrong = bytes.clone();
            wrong[at] = value;
            if let Ok((_, end)) = Message::decode(&wrong) {
                assert!(end <= wrong.len());
            }
        }
    }
}

/// pages_reach_end, page_count_is_least, page_count_is_positive, last_page_is_needed,
/// point_has_a_page, rest_is_on_last_page, neighbor_pages_share
#[test]
fn the_pages_of_a_poster_show_each_point() {
    let setup = PageSetup { orientation: Orientation::Portrait, ..PageSetup::for_tiles() };
    let text = PageText::default();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    for size in (1..2400).step_by(7).chain([539, 540, 541, 719, 720, 721, 1043, 1044, 1045, 1404, 1405]) {
        // One pixel is one point, so the size of the poster is a whole number of points.
        let poster = tiles(&setup, &Art::new(size, size, 72.0), Info { text: &text, bars: Bars::Rgb }).unwrap();
        let (rows, columns) = poster.grid;
        assert_eq!(poster.pages.len(), rows * columns);
        let end = size as f64;
        // The start of each page in the poster, the length of a page, and the length that it shows.
        let across: Vec<[f64; 3]> = poster.pages[..columns].iter().map(|p| [p.live.x - p.images[0].dst.x, p.live.w, p.trim.w]).collect();
        let down: Vec<[f64; 3]> = poster.pages.iter().step_by(columns).map(|p| [p.live.y - p.images[0].dst.y, p.live.h, p.trim.h]).collect();
        for pages in [across, down] {
            let [last, page, shown] = pages[pages.len() - 1];
            assert!(last + page >= end && near(last + shown, end), "the last page reaches the end");
            if pages.len() > 1 {
                assert!(last < end - setup.overlap, "the last page is not only overlap");
                assert!(pages[pages.len() - 2][0] + page < end, "one page less is not enough");
            }
            for (k, pair) in pages.windows(2).enumerate() {
                assert!(near(pair[0][0] + page - pair[1][0], setup.overlap), "pages {k} and {}", k + 1);
                assert!(near(pair[0][2], page), "each page before the last page is full");
            }
            assert!(near(pages[0][0], 0.0));
        }
    }
}

/// budget_decreases, budget_limits_steps, budget_for_image
#[test]
fn a_shader_with_an_endless_loop_stops() {
    let image = Surface::new(9, 7, Rgba8::new(10, 20, 30, 255));
    let run = |code: &str| -> Result<Surface, String> {
        let shader = compile(code).ready()?;
        Ok(to_surface(&render(&shader, &from_surface(&image), &Inputs::new(&shader))?))
    };
    let error = run("float a = coord.x;\nwhile (a > -1.0) { a += 1.0; }\ncolor.r = a;").unwrap_err();
    assert!(error.contains("line 2") && error.contains("steps"), "{error}");
    let result = run("float a = 0.0;\nwhile (a < 100.0) { a += 1.0; }\ncolor.r = a / 200.0;").unwrap();
    assert!(result.data.chunks_exact(4).all(|p| p[0] == 127 || p[0] == 128), "a loop inside the budget gives its result");
}

/// The corrections in the table "Defects in the engine" of docs/studio5/verification.md. A test
/// build stops at an overflow, so these calls show that the functions accept the largest values.
#[test]
fn values_at_the_limits_do_not_overflow() {
    // The whole part of the resolution in a PSD file has 16 bits.
    let mut doc = Document::new(2, 2, Rgba8::white());
    for (ppi, stored) in [(300, 300u32), (65_535, 65_535), (65_536, 65_535), (u32::MAX, 65_535)] {
        doc.ppi = ppi;
        let bytes = encode_psd(&doc);
        let at = bytes.windows(6).position(|b| b == b"8BIM\x03\xED").unwrap();
        assert_eq!(bytes[at + 12..at + 16], (stored << 16).to_be_bytes(), "{ppi}");
    }

    let white = Surface::new(12, 9, Rgba8::white());
    let shape = |kind, x, y, side| ShapeStyle {
        kind,
        fill: Rgba8::black(),
        stroke: Rgba8::black(),
        stroke_width: 3,
        corner_radius: 9,
        sides: 6,
        x,
        y,
        w: side,
        h: side,
    };
    use ShapeKind::{Ellipse, Line, Polygon, Rect as Box, RoundedRect, Star, Triangle};
    for kind in [Box, RoundedRect, Ellipse, Triangle, Polygon, Star, Line] {
        for (x, y) in [(-50, -50), (-50, 3), (3, -50), (50, 50), (i32::MIN, i32::MIN), (i32::MAX, i32::MAX)] {
            let mut s = white.clone_surface();
            rasterize_shape(&mut s, shape(kind, x, y, 10));
            assert!(s.data == white.data, "{kind:?} at {x}, {y} is outside of the picture");
        }
        rasterize_shape(&mut white.clone_surface(), shape(kind, i32::MIN, i32::MIN, u32::MAX));
    }

    let brush =
        |radius| BrushParams { mode: BrushMode::Brush, radius, hardness: 50, opacity: 255, flow: 255, color: Rgba8::black(), spacing_pct: 200 };
    let unused = Mask8::new(1, 1, 0);
    let ends = [(0, 0, 11, 8), (i32::MIN, i32::MIN, i32::MAX, i32::MAX), (i32::MAX, 4, i32::MIN, 4)];
    for (x0, y0, x1, y1) in ends {
        for radius in [0, 1, 250, 251, 21_474_837, u32::MAX] {
            let mut s = white.clone_surface();
            stroke_segment(&mut s, x0, y0, x1, y1, brush(radius), false, &unused);
            // A stroke with a radius above the limit is equal to a stroke at the limit.
            let mut limit = white.clone_surface();
            stroke_segment(&mut limit, x0, y0, x1, y1, brush(radius.min(250)), false, &unused);
            assert!(s.data == limit.data, "radius {radius}");
        }
        clone_stamp_segment(&mut white.clone_surface(), &white, x0, y0, x1, y1, x1, y0, 9, 255, false, &unused);
    }
    for seed in [0, u32::MAX - 1, u32::MAX] {
        assert_eq!(add_noise(&white, 100, false, seed).data.len(), white.data.len());
        assert_eq!(render_clouds(12, 9, Rgba8::white(), Rgba8::black(), seed).data.len(), white.data.len());
    }
}
