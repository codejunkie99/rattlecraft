use super::*;
use crate::rt_core::color::Rgba8;
use crate::studio5::smart::geom::{Placement, affine_quad, rect_quad};

/// A smooth color for each point of the plane.
fn smooth(x: f64, y: f64) -> [f64; 3] {
    [
        128.0 + 100.0 * (x / 23.0).sin() * (y / 31.0).cos(),
        128.0 + 90.0 * ((x + y) / 37.0).cos(),
        40.0 + 0.4 * x + 0.2 * y,
    ]
}

fn smooth_image(w: u32, h: u32) -> SourceImage {
    let mut s = Surface::new(w, h, Rgba8::black());
    for y in 0..h {
        for x in 0..w {
            let c = smooth(x as f64 + 0.5, y as f64 + 0.5).map(|v| v.round().clamp(0.0, 255.0) as u8);
            s.set_pixel(x, y, Rgba8::new(c[0], c[1], c[2], 255));
        }
    }
    SourceImage::new(s)
}

/// Noise with all alpha values, so an exact copy is easy to detect.
fn noise(w: u32, h: u32) -> Surface {
    let mut s = Surface::blank(w, h);
    let mut v = 0x1234_5678u32;
    for b in s.data.iter_mut() {
        v = v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *b = (v >> 24) as u8;
    }
    s
}

fn draw(img: &SourceImage, q: &Quad, sampling: Sampling) -> Raster {
    Placed::new(img.w(), img.h(), q, None).unwrap().draw(img, sampling, None, Detail::Final).unwrap()
}

/// The largest difference between the result and the smooth function at pixels with full
/// coverage that are not closer than `edge` source pixels to the border.
fn error(r: &Raster, inverse: impl Fn(f64, f64) -> Option<Point>, w: f64, h: f64, edge: f64) -> (f64, usize) {
    let (mut worst, mut n) = (0.0f64, 0);
    for y in 0..r.pixels.h {
        for x in 0..r.pixels.w {
            let Some([u, v]) = inverse(r.x as f64 + x as f64 + 0.5, r.y as f64 + y as f64 + 0.5) else { continue };
            if u < edge || v < edge || u > w - edge || v > h - edge {
                continue;
            }
            let p = r.pixels.get_pixel(x, y);
            assert_eq!(p.a, 255, "({x}, {y})");
            for (a, b) in [p.r, p.g, p.b].iter().zip(smooth(u, v)) {
                worst = worst.max((*a as f64 - b).abs());
            }
            n += 1;
        }
    }
    (worst, n)
}

#[test]
fn a_move_by_whole_pixels_copies_the_pixels() {
    let img = SourceImage::new(noise(37, 23));
    for s in [Sampling::Nearest, Sampling::Bilinear, Sampling::Bicubic, Sampling::BicubicSmoother] {
        // Noise from a chain of transforms is smaller than 1/1000 pixel.
        for d in [0.0, 1.0e-7, -4.0e-4] {
            let r = draw(&img, &rect_quad(-12.0 + d, 40.0 - d, 37.0, 23.0 + d), s);
            assert_eq!((r.x, r.y, r.pixels.w, r.pixels.h), (-12, 40, 37, 23));
            assert_eq!(r.pixels.data, img.surface.data, "{s:?} {d}");
        }
    }
}

#[test]
fn quarter_turns_and_flips_move_the_pixels_without_a_change() {
    let img = SourceImage::new(noise(19, 11));
    // Clear the color of transparent pixels, because a premultiplied sample cannot keep it.
    let clean = |s: &Surface| {
        let mut s = s.clone_surface();
        for p in s.data.chunks_exact_mut(4) {
            if p[3] == 0 {
                p.fill(0);
            }
        }
        s.data
    };
    let r = draw(&img, &[[11.0, 0.0], [11.0, 19.0], [0.0, 19.0], [0.0, 0.0]], Sampling::Bicubic);
    let turned = img.surface.rotate_90_cw();
    assert_eq!((r.pixels.w, r.pixels.h), (11, 19));
    assert_eq!(r.pixels.data, clean(&turned));
    let r = draw(&img, &[[19.0, 0.0], [0.0, 0.0], [0.0, 11.0], [19.0, 11.0]], Sampling::Bicubic);
    let mut flipped = img.surface.clone_surface();
    flipped.flip_h();
    assert_eq!(r.pixels.data, clean(&flipped));
    let r = draw(&img, &[[19.0, 11.0], [0.0, 11.0], [0.0, 0.0], [19.0, 0.0]], Sampling::Nearest);
    let mut half_turn = img.surface.clone_surface();
    half_turn.rotate_180();
    assert_eq!(r.pixels.data, half_turn.data);
}

#[test]
fn a_smooth_function_keeps_its_values_under_each_transform() {
    let img = smooth_image(300, 220);
    let (w, h) = (300.0, 220.0);
    let affine = |sx: f64, sy: f64, rot: f64, skew: f64| {
        affine_quad(w, h, &Placement { center: [151.3, 118.9], scale_x: sx, scale_y: sy, rotation_deg: rot, skew_deg: skew, perspective: false })
    };
    let cases: [(&str, Quad); 10] = [
        ("half", rect_quad(0.0, 0.0, 150.0, 110.0)),
        ("fraction", rect_quad(3.25, 7.5, 213.7, 101.3)),
        ("double", rect_quad(-20.0, -10.0, 600.0, 440.0)),
        ("one tenth", rect_quad(0.0, 0.0, 30.0, 22.0)),
        ("mirror", [[160.0, 0.0], [0.0, 0.0], [0.0, 90.0], [160.0, 90.0]]),
        ("rotate", affine(1.0, 1.0, 30.0, 0.0)),
        ("rotate and reduce", affine(0.4, 0.55, -117.0, 12.0)),
        ("rotate and enlarge", affine(1.9, 1.3, 11.0, -20.0)),
        ("one axis", affine(0.35, 2.4, 33.0, 0.0)),
        ("perspective", [[60.0, 20.0], [250.0, 40.0], [340.0, 260.0], [-30.0, 230.0]]),
    ];
    // The 8-bit values of the source and of the result each have a rounding error of 0.5, so
    // a perfect method has an error of 1.0 here. The two soft kernels also flatten the waves
    // of the function when they cover 10 or more source pixels.
    let limits = [
        (Sampling::Bilinear, 1.1, 3.0),
        (Sampling::Bicubic, 1.3, 1.0),
        (Sampling::BicubicSharper, 1.8, 1.5),
        (Sampling::BicubicSmoother, 1.05, 2.1),
    ];
    for (s, limit, tenth) in limits {
        for (name, q) in &cases {
            let r = draw(&img, q, s);
            let inv = Homography::from_rect(w, h, q).unwrap().inverse().unwrap();
            // The kernel for one tenth of the size reaches 20 source pixels.
            let (worst, n) = error(&r, |x, y| inv.apply(x, y), w, h, 24.0);
            assert!(n > 100, "{name}: {n} pixels");
            let limit = if *name == "one tenth" { tenth } else { limit };
            assert!(worst <= limit, "{name} {s:?}: error {worst}");
        }
    }
}

#[test]
fn a_reduction_averages_a_fine_pattern() {
    // A checkerboard with cells of one pixel has the mean value 127.5.
    let mut s = Surface::new(240, 240, Rgba8::black());
    for y in 0..240 {
        for x in (y % 2..240).step_by(2) {
            s.set_pixel(x, y, Rgba8::white());
        }
    }
    let img = SourceImage::new(s);
    let turned = affine_quad(
        240.0,
        240.0,
        &Placement { center: [100.0, 100.0], scale_x: 0.3, scale_y: 0.3, rotation_deg: 20.0, skew_deg: 0.0, perspective: false },
    );
    for q in [rect_quad(0.0, 0.0, 60.0, 60.0), rect_quad(0.0, 0.0, 73.0, 91.0), turned] {
        let r = draw(&img, &q, Sampling::Bicubic);
        for p in r.pixels.data.chunks_exact(4).filter(|p| p[3] == 255) {
            assert!((118..=138).contains(&p[0]), "{p:?}");
        }
        let hard = draw(&img, &q, Sampling::Nearest);
        assert!(hard.pixels.data.chunks_exact(4).all(|p| p[0] == 0 || p[0] == 255));
    }
}

#[test]
fn a_flat_color_stays_flat_and_the_alpha_shows_the_covered_area() {
    let img = SourceImage::new(Surface::new(50, 40, Rgba8::new(200, 30, 90, 255)));
    let quads = [
        rect_quad(2.25, 3.5, 17.5, 9.25),
        [[10.0, 4.0], [52.0, 15.0], [47.0, 41.0], [3.0, 30.0]],
        [[30.0, 0.0], [60.0, 30.0], [30.0, 60.0], [0.0, 30.0]],
    ];
    for q in quads {
        let r = draw(&img, &q, Sampling::Bicubic);
        let mut area = 0.0;
        for p in r.pixels.data.chunks_exact(4) {
            if p[3] > 0 {
                assert_eq!(&p[..3], &[200, 30, 90]);
            }
            area += p[3] as f64 / 255.0;
        }
        let exact: f64 = (0..4).map(|i| q[i][0] * q[(i + 1) % 4][1] - q[(i + 1) % 4][0] * q[i][1]).sum::<f64>() / 2.0;
        assert!((area - exact.abs()).abs() < 0.01 * exact.abs(), "{area} {exact}");
    }
}

#[test]
fn a_transparent_pixel_adds_no_color() {
    let mut s = Surface::new(80, 40, Rgba8::new(0, 255, 0, 0));
    for y in 0..40 {
        for x in 0..40 {
            s.set_pixel(x, y, Rgba8::new(255, 0, 0, 255));
        }
    }
    let img = SourceImage::new(s);
    let turned = affine_quad(
        80.0,
        40.0,
        &Placement { center: [40.0, 40.0], scale_x: 0.4, scale_y: 0.6, rotation_deg: 40.0, skew_deg: 0.0, perspective: false },
    );
    for q in [rect_quad(0.0, 0.0, 33.0, 17.0), rect_quad(0.0, 0.0, 170.0, 90.0), turned] {
        for detail in [Detail::Final, Detail::Draft] {
            let r = Placed::new(80, 40, &q, None).unwrap().draw(&img, Sampling::Bicubic, None, detail).unwrap();
            assert!(r.pixels.data.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255), "there is a soft edge");
            for p in r.pixels.data.chunks_exact(4).filter(|p| p[3] > 0) {
                assert_eq!(&p[..3], &[255, 0, 0]);
            }
        }
    }
}

#[test]
fn a_mesh_that_bends_nothing_agrees_with_the_corner_points() {
    let img = smooth_image(200, 160);
    // The mesh does an affine transform, and the quad is the source rectangle.
    let q = affine_quad(
        200.0,
        160.0,
        &Placement { center: [120.0, 90.0], scale_x: 0.7, scale_y: 0.9, rotation_deg: 15.0, skew_deg: 5.0, perspective: false },
    );
    let map = Homography::from_rect(200.0, 160.0, &q).unwrap();
    let points = WarpMesh::identity(2, 3, 200.0, 160.0).points.iter().map(|p| map.apply(p[0], p[1]).unwrap()).collect();
    let mesh = WarpMesh::uniform(2, 3, points).unwrap();
    let flat = draw(&img, &q, Sampling::Bicubic);
    let bent = Placed::new(200, 160, &rect_quad(0.0, 0.0, 200.0, 160.0), Some(&mesh))
        .unwrap()
        .draw(&img, Sampling::Bicubic, None, Detail::Final)
        .unwrap();
    assert_eq!((flat.x, flat.y, flat.pixels.w, flat.pixels.h), (bent.x, bent.y, bent.pixels.w, bent.pixels.h));
    for (i, (a, b)) in flat.pixels.data.iter().zip(&bent.pixels.data).enumerate() {
        assert!(a.abs_diff(*b) <= 2, "byte {i}: {a} {b}");
    }
}

#[test]
fn a_bent_mesh_puts_each_source_point_at_its_mesh_point() {
    let (w, h) = (240u32, 180u32);
    let img = smooth_image(w, h);
    let mut points = WarpMesh::identity(1, 1, w as f64, h as f64).points.to_vec();
    // An arch: the middle control points move up, and one side moves out.
    for r in 0..4 {
        points[r * 4 + 1][1] -= 60.0;
        points[r * 4 + 2][1] -= 45.0;
        points[r * 4 + 3][0] += 25.0;
    }
    let mesh = WarpMesh::uniform(1, 1, points).unwrap();
    let quad = [[20.0, 60.0], [250.0, 70.0], [260.0, 260.0], [10.0, 240.0]];
    let map = Homography::from_rect(w as f64, h as f64, &quad).unwrap();
    let placed = Placed::new(w, h, &quad, Some(&mesh)).unwrap();
    let r = placed.draw(&img, Sampling::Bicubic, None, Detail::Final).unwrap();
    let mut n = 0;
    for i in 1..40 {
        for k in 1..40 {
            let (u, v) = (i as f64 / 40.0, k as f64 / 40.0);
            let m = mesh.eval(u, v).p;
            let p = map.apply(m[0], m[1]).unwrap();
            // Read the result between its pixels.
            let got = bilinear(&r.pixels, true, p[0] - r.x as f64, p[1] - r.y as f64);
            for (a, b) in got.iter().zip(smooth(u * w as f64, v * h as f64)) {
                assert!((*a as f64 - b).abs() < 1.5, "({u}, {v}): {a} {b}");
            }
            n += 1;
        }
    }
    assert_eq!(n, 39 * 39);
    // The interior has no holes.
    let c = map.apply(120.0, 60.0).unwrap();
    assert_eq!(r.pixels.get_pixel((c[0] - r.x as f64) as u32, (c[1] - r.y as f64) as u32).a, 255);
}

#[test]
fn a_folded_mesh_and_an_extreme_shape_give_no_panic() {
    let img = SourceImage::new(noise(33, 21));
    let mut points = WarpMesh::identity(2, 1, 33.0, 21.0).points.to_vec();
    points.reverse();
    points[4] = [400.0, -300.0];
    points[17] = [-200.0, 90.0];
    let mesh = WarpMesh::uniform(2, 1, points).unwrap();
    for s in [Sampling::Nearest, Sampling::Bilinear, Sampling::Bicubic] {
        for detail in [Detail::Final, Detail::Draft] {
            let p = Placed::new(33, 21, &rect_quad(0.0, 0.0, 60.0, 50.0), Some(&mesh)).unwrap();
            let r = p.draw(&img, s, Some(PixelRect::new(-40, -40, 120, 120)), detail).unwrap();
            assert!(r.pixels.data.iter().any(|v| *v > 0));
            for q in [
                rect_quad(0.4, 0.4, 0.05, 0.05),
                rect_quad(-5000.0, 3.0, 9000.0, 0.02),
                [[0.0, 0.0], [900000.0, 1.0], [900000.0, 60.0], [0.0, 3.0]],
                [[0.0, 0.0], [100.0, 0.0], [51.0, 40.0], [49.0, 40.0]],
            ] {
                let p = Placed::new(33, 21, &q, None).unwrap();
                p.draw(&img, s, Some(PixelRect::new(-8, -8, 64, 64)), detail).unwrap();
            }
        }
    }
    // One pixel fills any shape.
    let dot = SourceImage::new(Surface::new(1, 1, Rgba8::new(9, 8, 7, 255)));
    let r = draw(&dot, &[[0.0, 0.0], [30.0, 5.0], [28.0, 30.0], [2.0, 25.0]], Sampling::Bicubic);
    assert_eq!(r.pixels.get_pixel(14, 14), Rgba8::new(9, 8, 7, 255));
}

#[test]
fn a_clip_gives_the_same_pixels_as_the_complete_result() {
    let img = smooth_image(160, 120);
    let turned = [[30.0, -20.0], [190.0, 30.0], [150.0, 170.0], [-10.0, 110.0]];
    for q in [rect_quad(-31.0, -17.0, 310.5, 200.25), turned] {
        let p = Placed::new(160, 120, &q, None).unwrap();
        let full = p.draw(&img, Sampling::Bicubic, None, Detail::Final).unwrap();
        let clip = PixelRect::new(13, 21, 50, 40);
        let part = p.draw(&img, Sampling::Bicubic, Some(clip), Detail::Final).unwrap();
        assert_eq!((part.x, part.y, part.pixels.w, part.pixels.h), (13, 21, 50, 40));
        for y in 0..40 {
            for x in 0..50 {
                let a = part.pixels.get_pixel(x, y);
                let b = full.pixels.get_pixel((13 + x as i32 - full.x) as u32, (21 + y as i32 - full.y) as u32);
                for (a, b) in [(a.r, b.r), (a.g, b.g), (a.b, b.b), (a.a, b.a)] {
                    assert!(a.abs_diff(b) <= 1, "({x}, {y})");
                }
            }
        }
    }
    let p = Placed::new(160, 120, &rect_quad(0.0, 0.0, 160.0, 120.0), None).unwrap();
    let none = p.draw(&img, Sampling::Bicubic, Some(PixelRect::new(500, 0, 10, 10)), Detail::Final).unwrap();
    assert_eq!((none.pixels.w, none.pixels.h, none.pixels.data[3]), (1, 1, 0));
}

#[test]
fn a_very_large_shape_has_exact_edges_after_the_clip() {
    let img = SourceImage::new(Surface::new(100, 100, Rgba8::white()));
    // The left edge of the shape is at x = 10.5 and has a small slope.
    let q = [[10.5, -500000.0], [900000.0, -500000.0], [900000.0, 500000.0], [10.5, 500000.0]];
    let p = Placed::new(100, 100, &[q[0], q[1], q[2], [10.5001, 500000.0]], None).unwrap();
    let r = p.draw(&img, Sampling::Bicubic, Some(PixelRect::new(0, 0, 32, 32)), Detail::Final).unwrap();
    for y in 0..32 {
        let edge = r.pixels.get_pixel(10 - r.x as u32, y).a;
        assert!(edge.abs_diff(127) <= 1, "{edge}");
        assert_eq!(r.pixels.get_pixel(11 - r.x as u32, y).a, 255);
    }
}

#[test]
fn a_draft_is_close_to_the_final_result() {
    let img = smooth_image(400, 300);
    for q in [rect_quad(0.0, 0.0, 100.0, 75.0), [[20.0, 10.0], [220.0, 40.0], [180.0, 190.0], [0.0, 150.0]]] {
        let p = Placed::new(400, 300, &q, None).unwrap();
        let (a, b) = (
            p.draw(&img, Sampling::Bicubic, None, Detail::Final).unwrap(),
            p.draw(&img, Sampling::Bicubic, None, Detail::Draft).unwrap(),
        );
        let worst = a.pixels.data.iter().zip(&b.pixels.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 14, "{worst}");
    }
}

#[test]
fn the_result_does_not_depend_on_the_number_of_threads() {
    let img = SourceImage::new(noise(90, 70));
    let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    for q in [rect_quad(0.0, 0.0, 41.0, 33.0), [[10.0, 0.0], [90.0, 20.0], [70.0, 90.0], [0.0, 60.0]]] {
        let many = draw(&img, &q, Sampling::Bicubic);
        let single = one.install(|| draw(&img, &q, Sampling::Bicubic));
        assert_eq!(many.pixels.data, single.pixels.data);
    }
}

#[test]
fn a_source_with_another_size_is_refused() {
    let img = SourceImage::new(Surface::blank(10, 10));
    let p = Placed::new(20, 10, &rect_quad(0.0, 0.0, 5.0, 5.0), None).unwrap();
    assert!(p.draw(&img, Sampling::Bicubic, None, Detail::Final).is_err());
    let huge = Placed::new(10, 10, &rect_quad(0.0, 0.0, 90000.0, 5.0), None).unwrap();
    assert!(huge.draw(&img, Sampling::Bicubic, None, Detail::Final).is_err());
}

#[test]
fn the_sampling_names_are_complete() {
    for s in Sampling::ALL {
        assert_eq!(Sampling::from_name(s.name()), Some(s));
    }
    assert_eq!(Sampling::from_name("BICUBIC"), Some(Sampling::Bicubic));
    assert_eq!(Sampling::from_name("sinc"), None);
}
