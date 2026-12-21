//! Looks that build the image again: screens, pixels, triangles, characters and projections.

use rayon::prelude::*;

use super::buf::{Img, Plane, blur, lum, mix, mix3, oklab, rgb, shrink, smoothstep, to_linear, to_srgb};
use super::delaunay::Mesh;
use super::flow::flow_of;
use super::noise::{hash, rnd, value};
use super::raster::{Border, fill_map};
use super::segment::{closest, palette};
use super::{RISING, color, degrees, inks, level, percent, px};
use crate::studio5::filters::registry::{FilterContext, ParamSpec, Values};

type Out = Result<Img, String>;

const MASKS: &[&str] = &["Aperture Grille", "Shadow Mask", "Slot Mask", "None"];
const PALETTES: &[&str] = &["Adaptive", "PICO-8", "Game Boy", "Commodore 64", "CGA", "ZX Spectrum", "Grayscale"];
const DITHERS: &[&str] = &["None", "Bayer 2x2", "Bayer 4x4", "Bayer 8x8", "Floyd-Steinberg", "Atkinson"];
const CHARSETS: &[&str] = &["Full ASCII", "Simple", "Letters", "Binary"];
const TEXT_COLORS: &[&str] = &["Image", "Foreground and Background", "Green Screen"];

filters! { "Looks";
    "filter.plugin.glitch", "Glitch…", recolored(glitch),
        "Errors of a digital video: shifted blocks, separate color channels, wrong macro blocks and sorted pixels.",
        [percent("amount", "Amount", 0, 100, 50), px("blockHeight", "Block Height", 2, 200, 28), px("channelShift", "Channel Shift", 0, 100, 8),
         percent("corruption", "Corruption", 0, 100, 25), percent("pixelSort", "Pixel Sort", 0, 100, 0), percent("scanlines", "Scanlines", 0, 100, 20)];
    "filter.plugin.crt", "CRT Screen…", recolored(crt),
        "A picture tube: color mask, scanlines, curved glass, glow and dark corners.",
        [ParamSpec::choice("mask", "Mask", MASKS, 0), px("maskSize", "Mask Size", 2, 24, 3), percent("maskStrength", "Mask Strength", 0, 100, 45), percent("scanlines", "Scanlines", 0, 100, 45),
         px("lineHeight", "Line Height", 2, 24, 4), percent("curvature", "Curvature", 0, 100, 25), percent("bloom", "Bloom", 0, 100, 40), px("convergence", "Convergence Error", 0, 10, 1), percent("vignette", "Vignette", 0, 100, 35)];
    "filter.plugin.pixelArt", "Pixel Art…", recolored(pixel_art),
        "Large pixels in the colors of a palette, with optional dither.",
        [px("cellSize", "Cell Size", 1, 64, 6), ParamSpec::choice("palette", "Palette", PALETTES, 0), level("colors", "Colors", 2, 64, 16), ParamSpec::choice("dither", "Dither", DITHERS, 2), percent("ditherStrength", "Dither Strength", 0, 100, 60)];
    "filter.plugin.lowPoly", "Low Poly…", recolored(low_poly),
        "Triangles with one color. The corners lie on the edges of the image.",
        [px("cellSize", "Cell Size", 6, 200, 32), percent("edgeSnap", "Snap to Edges", 0, 100, 85), percent("facets", "Facet Light", 0, 100, 20), percent("outline", "Outline", 0, 100, 0)];
    "filter.plugin.asciiArt", "ASCII Art…", recolored(ascii_art),
        "Characters whose shape and weight are closest to each part of the image.",
        [px("characterWidth", "Character Width", 4, 64, 9), ParamSpec::choice("characters", "Characters", CHARSETS, 0), ParamSpec::choice("colors", "Colors", TEXT_COLORS, 0), percent("contrast", "Contrast", 0, 100, 40), ParamSpec::bool("invert", "Dark Text on Light", false)];
    "filter.plugin.isometricTiles", "Isometric Tiles…", recolored(isometric_tiles),
        "Blocks in isometric view. Bright parts of the image give high blocks.",
        [px("tileSize", "Tile Size", 6, 200, 28), percent("height", "Height", 0, 200, 80), percent("contrast", "Side Contrast", 0, 100, 60)];
    "filter.plugin.kaleidoscope", "Kaleidoscope…", moved(kaleidoscope),
        "Mirrored segments around the center. The alpha moves with the image.",
        [level("segments", "Segments", 2, 32, 6), degrees("rotation", "Rotation", -180, 180, 0), percent("centerX", "Source Center X", 0, 100, 50), percent("centerY", "Source Center Y", 0, 100, 50), percent("zoom", "Zoom", 25, 400, 100)];
    "filter.plugin.tinyPlanet", "Tiny Planet…", moved(tiny_planet),
        "Stereographic projection of a panorama: the lower edge becomes the ground of a planet. The alpha moves with the image.",
        [percent("zoom", "Zoom", 10, 400, 100), degrees("rotation", "Rotation", -180, 180, 0), ParamSpec::bool("insideOut", "Inside Out", false), percent("seamBlend", "Seam Blend", 0, 50, 12)];
}

fn part(v: &Values, key: &str) -> f32 {
    v.float(key) / 100.0
}

/// Sorts runs of pixels by brightness in each row. A run ends at a dark or a very light pixel.
fn sort_rows(img: &Img, amount: f32, seed: u32) -> Img {
    let mut out = img.clone();
    let (lo, hi) = (0.5 - 0.42 * amount, 0.5 + 0.45 * amount);
    out.v.par_chunks_mut(img.w).enumerate().for_each(|(y, row)| {
        // Groups of rows sort together, or the result looks like noise.
        if value(y as f32 * 0.06, 0.5, seed) > 0.25 + 0.75 * amount {
            return;
        }
        let mut x = 0;
        while x < row.len() {
            let limit = 12 + (hash(x as i32, y as i32 / 3, seed) % 240) as usize;
            let n = row[x..].iter().take(limit).take_while(|p| (lo..hi).contains(&lum(**p))).count();
            if n > 1 {
                row[x..x + n].sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
            }
            x += n.max(1);
        }
    });
    out
}

fn glitch(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let amount = part(v, "amount");
    let block = v.float("blockHeight").max(2.0);
    let split = v.float("channelShift").max(0.0);
    let (broken, sort, lines) = (part(v, "corruption"), part(v, "pixelSort"), part(v, "scanlines"));
    let sorted = if sort > 0.0 { sort_rows(s, sort, cx.seed) } else { s.clone() };
    let (w, seed) = (s.w as i32, cx.seed);
    // The offset of each row, and the row group for the channel offset.
    let rows: Vec<(i32, i32, i32)> = (0..s.h as i32)
        .map(|y| {
            let yf = y as f32 + block * value(y as f32 / block * 0.7, 9.0, seed);
            let (a, b) = ((yf / block) as i32, (yf / (block * 0.27).max(1.0)) as i32);
            let mut dx = 0.0;
            if rnd(a, 1, seed) < 0.15 + 0.45 * amount {
                dx += (rnd(a, 2, seed) - 0.5) * w as f32 * 0.22 * amount;
            }
            if rnd(b, 3, seed) < 0.22 * amount {
                dx += (rnd(b, 4, seed) - 0.5) * w as f32 * 0.35 * amount;
            }
            let tear = split * amount * 2.0 * (0.5 + rnd(b, 5, seed));
            (dx.round() as i32, tear.round() as i32, a)
        })
        .collect();
    let cell = (block * 0.45).clamp(4.0, 32.0) as i32;
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let (dx, tear, _) = rows[y];
        let (xi, yi) = (x as i32, y as i32);
        // The columns wrap, as in a video signal with a wrong start.
        let at = |x: i32, y: i32| sorted.at(x.rem_euclid(w), y);
        let (bx, by) = (xi.div_euclid(cell * 2), yi.div_euclid(cell));
        let near = value(bx as f32 * 0.35, by as f32 * 0.6, seed ^ 7);
        let mut p = [at(xi + dx - tear, yi)[0], at(xi + dx, yi)[1], at(xi + dx + tear, yi)[2], 1.0];
        if broken > 0.0 && near > 1.0 - 0.42 * broken && rnd(bx, by, seed ^ 8) < 0.35 + 0.5 * broken {
            // A wrong macro block: a copy from another place, a flat block or swapped channels.
            let k = hash(bx, by, seed ^ 11);
            let (ox, oy) = (((k >> 4) % 13) as i32 - 6, ((k >> 8) % 9) as i32 - 4);
            let q = at(xi + ox * cell * 2, yi + oy * cell);
            p = match k % 4 {
                0 | 1 => q,
                2 => at((bx + ox) * cell * 2, (by + oy) * cell),
                _ => [q[2], q[0], q[1], 1.0],
            };
        }
        let line = 1.0 - lines * 0.55 * if yi % 3 == 2 { 1.0 } else { 0.0 };
        rgb(p, |c| c * line)
    }))
}

fn crt(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let kind = v.choice("mask");
    let pitch = v.float("maskSize").max(1.0);
    let line = v.float("lineHeight").max(1.0);
    let (mask, scan, bend) = (part(v, "maskStrength"), part(v, "scanlines"), part(v, "curvature") * 0.16);
    let (bloom, dark) = (part(v, "bloom"), part(v, "vignette"));
    let miss = v.float("convergence").max(0.0);
    let light = to_linear(s);
    let glow = blur(&light, 1.5 + line * 1.4);
    let (w, h) = (s.w as f32, s.h as f32);
    // The mean of the mask is 1, so the picture keeps its brightness.
    let color_mask = |x: f32, y: f32| -> [f32; 3] {
        let (cell, gap) = match kind {
            0 => (x / pitch, 1.0),
            // The rows of a shadow mask move by one half of a cell.
            1 => {
                let row = (y / (pitch * 0.9)).floor();
                let d = (y / (pitch * 0.9) - row - 0.5).abs() * 2.0;
                (x / pitch + 0.5 * row.rem_euclid(2.0), 1.25 - 0.5 * d)
            }
            2 => {
                let column = (x / pitch).floor();
                let t = y / (pitch * 2.0) + 0.5 * column.rem_euclid(2.0);
                let d = (t - t.floor() - 0.5).abs() * 2.0;
                (x / pitch, 1.12 - 0.6 * smoothstep(0.6, 1.0, d))
            }
            _ => return [1.0; 3],
        };
        let t = cell - cell.floor();
        std::array::from_fn(|i| {
            // The distance to the center of this phosphor stripe, around the cell.
            let d = (t - (i as f32 + 0.5) / 3.0).abs();
            let d = d.min(1.0 - d);
            let on = 1.0 - smoothstep(0.10, 0.30, d);
            1.0 - mask + mask * on * gap * 2.5
        })
    };
    let out = Img::from_fn(s.w, s.h, |x, y| {
        let (xf, yf) = (x as f32, y as f32);
        let (u, t) = ((xf + 0.5) / w * 2.0 - 1.0, (yf + 0.5) / h * 2.0 - 1.0);
        let (cu, ct) = (u * (1.0 + bend * t * t), t * (1.0 + bend * u * u));
        // The dark border of the tube has a smooth edge.
        let inside = smoothstep(0.0, 2.5, (1.0 - cu.abs()) * w * 0.5 + 0.5) * smoothstep(0.0, 2.5, (1.0 - ct.abs()) * h * 0.5 + 0.5);
        let inside = if bend > 0.0 { inside } else { 1.0 };
        let (sx, sy) = ((cu + 1.0) * 0.5 * w - 0.5, (ct + 1.0) * 0.5 * h - 0.5);
        let g = light.sample(sx, sy);
        let c = if miss > 0.0 { [light.sample(sx - miss, sy)[0], g[1], light.sample(sx + miss, sy)[2]] } else { [g[0], g[1], g[2]] };
        let halo = glow.sample(sx, sy);
        let m = color_mask(xf, yf);
        let phase = (sy + 0.5) / line;
        let d = (phase - phase.floor() - 0.5).abs() * 2.0;
        let edge = 1.0 - dark * 0.7 * smoothstep(0.35, 1.6, u * u + t * t);
        let mut o = [0.0, 0.0, 0.0, 1.0];
        for i in 0..3 {
            // A bright beam is wider, so the lines disappear in the highlights.
            let width = 0.42 + 0.45 * c[i].max(0.0).sqrt();
            let beam = 1.0 - scan + scan * (-(d / width).powi(2)).exp() * 1.45;
            let lit = c[i] * beam * m[i] + halo[i] * bloom * 0.45;
            o[i] = lit * (1.0 + 0.10 * mask) * edge * inside;
        }
        o
    });
    Ok(to_srgb(&out))
}

const PICO: &[u32] = &[
    0x000000, 0x1D2B53, 0x7E2553, 0x008751, 0xAB5236, 0x5F574F, 0xC2C3C7, 0xFFF1E8, 0xFF004D, 0xFFA300, 0xFFEC27, 0x00E436, 0x29ADFF, 0x83769C,
    0xFF77A8, 0xFFCCAA,
];
const GAME_BOY: &[u32] = &[0x0F380F, 0x306230, 0x8BAC0F, 0x9BBC0F];
const C64: &[u32] = &[
    0x000000, 0xFFFFFF, 0x68372B, 0x70A4B2, 0x6F3D86, 0x588D43, 0x352879, 0xB8C76F, 0x6F4F25, 0x433900, 0x9A6759, 0x444444, 0x6C6C6C, 0x9AD284,
    0x6C5EB5, 0x959595,
];
const CGA: &[u32] = &[0x000000, 0x55FFFF, 0xFF55FF, 0xFFFFFF];
const SPECTRUM: &[u32] = &[
    0x000000, 0x0000D7, 0xD70000, 0xD700D7, 0x00D700, 0x00D7D7, 0xD7D700, 0xD7D7D7, 0x0000FF, 0xFF0000, 0xFF00FF, 0x00FF00, 0x00FFFF, 0xFFFF00,
    0xFFFFFF,
];

fn pixel_art(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let cell = v.int("cellSize").clamp(1, 512) as usize;
    let count = v.int("colors").clamp(2, 64) as usize;
    let force = part(v, "ditherStrength");
    let mut small = shrink(s, cell);
    let list = |c: &[u32]| c.iter().map(|c| color([(c >> 16) as u8, (c >> 8) as u8, *c as u8])).collect::<Vec<_>>();
    let colors = match v.choice("palette") {
        0 => palette(&small, count),
        1 => list(PICO),
        2 => list(GAME_BOY),
        3 => list(C64),
        4 => list(CGA),
        5 => list(SPECTRUM),
        _ => (0..count)
            .map(|i| {
                let c = i as f32 / (count - 1) as f32;
                [c, c, c, 1.0]
            })
            .collect(),
    };
    // The colors of the Game Boy are four tones of one green, so only the lightness selects the
    // color. With the complete distance, a pale pixel gets the third tone and not the lightest
    // one, because the lightest green is a little stronger.
    let tones = v.choice("palette") == 2;
    let key = |p: [f32; 4]| {
        let c = oklab(p);
        if tones { [c[0], 0.0, 0.0] } else { c }
    };
    let centers: Vec<[f32; 3]> = colors.iter().map(|c| key(*c)).collect();
    let pick = |p: [f32; 4]| colors[closest(&centers, &key(p))];
    match v.choice("dither") {
        0 => small = small.map(pick),
        n @ 1..=3 => {
            let size = 1usize << n;
            // The order of the thresholds comes from the bits of the position.
            let rank = |x: usize, y: usize| {
                let (x, y) = (x % size, y % size);
                (0..n).fold(0, |r, b| r * 4 + [0, 2, 3, 1][((y >> b) & 1) * 2 + ((x >> b) & 1)]) as f32
            };
            // A palette with few colors needs a larger threshold range.
            let range = force * 1.1 / (colors.len() as f32).cbrt();
            small.update(|x, y, p| {
                let t = (rank(x, y) + 0.5) / (size * size) as f32 - 0.5;
                pick(rgb(p, |c| c + t * range))
            });
        }
        n => {
            // Each pixel gives its error to the next pixels: offset x, offset y and weight.
            let spread: &[(isize, usize, f32)] = if n == 4 {
                &[(1, 0, 7.0 / 16.0), (-1, 1, 3.0 / 16.0), (0, 1, 5.0 / 16.0), (1, 1, 1.0 / 16.0)]
            } else {
                &[(1, 0, 0.125), (2, 0, 0.125), (-1, 1, 0.125), (0, 1, 0.125), (1, 1, 0.125), (0, 2, 0.125)]
            };
            for y in 0..small.h {
                for x in 0..small.w {
                    let want = rgb(small.get(x, y), |c| c.clamp(-0.2, 1.2));
                    let got = pick(rgb(want, |c| c.clamp(0.0, 1.0)));
                    small.v[y * small.w + x] = got;
                    for (dx, dy, k) in spread {
                        let (nx, ny) = (x as isize + dx, y + dy);
                        if nx >= 0 && (nx as usize) < small.w && ny < small.h {
                            let q = &mut small.v[ny * small.w + nx as usize];
                            for i in 0..3 {
                                q[i] += (want[i] - got[i]) * k * force;
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(Img::from_fn(s.w, s.h, |x, y| small.get(x / cell, y / cell)))
}

fn low_poly(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let (w, h) = (s.w as f32, s.h as f32);
    // The limit keeps the number of triangles below about one million.
    let size = v.float("cellSize").max(4.0).max((w * h / 400_000.0).sqrt());
    let (snap, facets, outline) = (part(v, "edgeSnap"), part(v, "facets"), part(v, "outline"));
    let flow = flow_of(s, (size * 0.05).clamp(0.8, 3.0), RISING);
    let (nx, ny) = ((w / size).ceil() as i32, (h / size).ceil() as i32);
    let points: Vec<[f64; 2]> = (0..(nx + 1) * (ny + 1))
        .into_par_iter()
        .map(|i| {
            let row = i / (nx + 1);
            // Every second row runs back, so the next point is always near the last triangle.
            let col = if row % 2 == 0 { i % (nx + 1) } else { nx - i % (nx + 1) };
            let j = |k: u32| (rnd(col, row, cx.seed ^ k) - 0.5) * 0.55;
            let (mut x, mut y) = ((col as f32 + j(1)) * w / nx as f32, (row as f32 + j(2)) * h / ny as f32);
            let r = size * 0.48;
            let step = (size / 14.0).max(1.0);
            let n = (r / step) as i32;
            let mut best = (0.03, x, y);
            for a in -n..=n {
                for b in -n..=n {
                    let (dx, dy) = (a as f32 * step, b as f32 * step);
                    let d2 = (dx * dx + dy * dy) / (r * r);
                    if d2 <= 1.0 {
                        let f = flow.at((x + dx) as i32, (y + dy) as i32)[3] * (1.0 - 0.35 * d2);
                        if f > best.0 {
                            best = (f, x + dx, y + dy);
                        }
                    }
                }
            }
            x = mix(x, best.1, snap);
            y = mix(y, best.2, snap);
            // The points of the outer rows stay on the border of the image.
            if col == 0 || col == nx {
                x = if col == 0 { 0.0 } else { w };
            }
            if row == 0 || row == ny {
                y = if row == 0 { 0.0 } else { h };
            }
            [x.clamp(0.0, w) as f64, y.clamp(0.0, h) as f64]
        })
        .collect();
    let mut mesh = Mesh::new(0.0, 0.0, w as f64, h as f64);
    let mut near = 0;
    for p in points {
        mesh.insert(p, &mut near);
    }
    let soft = blur(s, size * 0.10);
    let colors: Vec<[f32; 4]> = mesh
        .tri
        .par_iter()
        .enumerate()
        .map(|(n, t)| {
            let c = t.map(|i| mesh.points[i as usize]);
            // Seven points inside the triangle give its mean color without the corners, which
            // lie on edges.
            const AT: [[f64; 3]; 7] =
                [[0.34, 0.33, 0.33], [0.6, 0.2, 0.2], [0.2, 0.6, 0.2], [0.2, 0.2, 0.6], [0.44, 0.44, 0.12], [0.44, 0.12, 0.44], [0.12, 0.44, 0.44]];
            let mut sum = [0.0f32; 4];
            for k in AT {
                let at = |i: usize| (c[0][i] * k[0] + c[1][i] * k[1] + c[2][i] * k[2]) as f32 - 0.5;
                let p = soft.sample(at(0), at(1));
                (0..3).for_each(|i| sum[i] += p[i] / 7.0);
            }
            let light = 1.0 + (rnd(n as i32, 7, cx.seed) - 0.5) * 0.7 * facets;
            [sum[0] * light, sum[1] * light, sum[2] * light, 1.0]
        })
        .collect();
    let mut borders = Vec::with_capacity(mesh.tri.len() * 2);
    for (t, (tri, next)) in mesh.tri.iter().zip(&mesh.next).enumerate() {
        for i in 0..3 {
            let n = next[i];
            // Two triangles share an edge. The one with the smaller number adds it.
            if n != u32::MAX && (n as usize) < t {
                continue;
            }
            let at = |k: u32| mesh.points[k as usize].map(|v| v as f32);
            let (a, b) = (at(tri[(i + 1) % 3]), at(tri[(i + 2) % 3]));
            let own = colors[t];
            let other = colors.get(n as usize).copied().unwrap_or([0.0; 4]);
            // This triangle is on the left side of an edge that goes down.
            let k = if b[1] > a[1] { 1.0 } else { -1.0 };
            borders.push(Border { a, b, step: std::array::from_fn(|c| (other[c] - own[c]) * k) });
        }
    }
    let mut out = fill_map(s.w, s.h, &borders);
    if outline > 0.0 {
        let mut lines = Plane { w: s.w, h: s.h, v: vec![0.0; s.v.len()] };
        borders.iter().for_each(|b| draw_line(&mut lines, b.a, b.b, 1.1));
        out = out.zip(&lines, |p, l| rgb(p, |c| c * (1.0 - l * outline)));
    }
    Ok(out)
}

/// Draws a line with soft sides. Lines that cross do not add up.
fn draw_line(p: &mut Plane, a: [f32; 2], b: [f32; 2], width: f32) {
    let steep = (b[1] - a[1]).abs() > (b[0] - a[0]).abs();
    let (m, n) = if steep { (1, 0) } else { (0, 1) };
    let (a, b) = if a[m] <= b[m] { (a, b) } else { (b, a) };
    let len = b[m] - a[m];
    if !(len > 1e-3) {
        return;
    }
    let slope = (b[n] - a[n]) / len;
    let k = 1.0 / (1.0 + slope * slope).sqrt();
    let limit = if steep { p.h } else { p.w } as f32;
    let mut i = (a[m] - 0.5).ceil().max(0.0);
    while i <= b[m] - 0.5 && i < limit {
        let c = a[n] + (i + 0.5 - a[m]) * slope - 0.5;
        for j in (c - width).floor() as i32..=(c + width).ceil() as i32 {
            let (x, y) = if steep { (j, i as i32) } else { (i as i32, j) };
            if x >= 0 && y >= 0 && (x as usize) < p.w && (y as usize) < p.h {
                let cover = (width * 0.5 + 0.5 - (j as f32 - c).abs() * k).clamp(0.0, 1.0);
                let q = &mut p.v[y as usize * p.w + x as usize];
                *q = q.max(cover);
            }
        }
        i += 1.0;
    }
}

/// The zones of a character cell for the comparison of shapes: columns and rows.
const ZONES: (usize, usize) = (2, 4);

fn ascii_art(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let cw = v.int("characterWidth").clamp(3, 256) as usize;
    let ch = cw * 2;
    let chars: String = match v.choice("characters") {
        0 => (' '..='~').collect(),
        1 => " .:-=+*#%@".into(),
        2 => std::iter::once(' ').chain('A'..='Z').chain('a'..='z').collect(),
        _ => " 01".into(),
    };
    let bytes = crate::text_engine::TypeFont::JetBrainsMono.font_bytes();
    let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).map_err(|e| format!("The font is not valid: {e}"))?;
    // One em is 1 / 0.6 of the width of a character in this font.
    let em = cw as f32 / 0.6;
    let (zx, zy) = ZONES;
    let glyphs: Vec<(Vec<f32>, [f32; 8])> = chars
        .chars()
        .map(|c| {
            let (m, bitmap) = font.rasterize(c, em);
            let mut cell = vec![0.0f32; cw * ch];
            let top = (ch as f32 * 0.76) as i32 - m.ymin - m.height as i32;
            for (i, b) in bitmap.iter().enumerate() {
                let (x, y) = (m.xmin + (i % m.width) as i32, top + (i / m.width) as i32);
                if x >= 0 && y >= 0 && (x as usize) < cw && (y as usize) < ch {
                    cell[y as usize * cw + x as usize] = *b as f32 / 255.0;
                }
            }
            let mut zones = [0.0f32; 8];
            for (i, c) in cell.iter().enumerate() {
                zones[(i / cw) * zy / ch * zx + (i % cw) * zx / cw] += c * (zx * zy) as f32 / (cw * ch) as f32;
            }
            (cell, zones)
        })
        .collect();
    let full = glyphs.iter().map(|g| g.1.iter().sum::<f32>() / 8.0).fold(1e-3, f32::max);
    let (dark_text, k) = (v.bool("invert"), part(v, "contrast"));
    let (nx, ny) = (s.w.div_ceil(cw), s.h.div_ceil(ch));
    // For each cell: the mean color, and the number of the best character.
    let cells = Img::from_fn(nx, ny, |i, j| {
        let mut sum = [0.0f32; 4];
        let mut zones = [(0.0f32, 0.0f32); 8];
        for y in (j * ch)..((j + 1) * ch).min(s.h) {
            for x in (i * cw)..((i + 1) * cw).min(s.w) {
                let p = s.get(x, y);
                (0..3).for_each(|c| sum[c] += p[c]);
                sum[3] += 1.0;
                let z = &mut zones[(y - j * ch) * zy / ch * zx + (x - i * cw) * zx / cw];
                *z = (z.0 + lum(p), z.1 + 1.0);
            }
        }
        let mean = sum.map(|c| c / sum[3].max(1.0));
        let l = lum(mean);
        let want = zones.map(|z| {
            // Zones outside the image take the mean tone of the cell.
            let t = if z.1 > 0.0 { z.0 / z.1 } else { l };
            let t = ((t - 0.5) * (1.0 + k) + 0.5).clamp(0.0, 1.0);
            full * if dark_text { 1.0 - t } else { t }
        });
        let score = |g: &[f32; 8]| {
            let tone: f32 = want.iter().sum::<f32>() - g.iter().sum::<f32>();
            // The weight of the character is more important than its shape.
            want.iter().zip(g).map(|(a, b)| (a - b) * (a - b)).sum::<f32>() + tone * tone * 0.30
        };
        let best = (0..glyphs.len()).min_by(|a, b| score(&glyphs[*a].1).total_cmp(&score(&glyphs[*b].1))).unwrap_or(0);
        [mean[0], mean[1], mean[2], best as f32]
    });
    let (fg, bg) = inks(cx);
    let mode = v.choice("colors");
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let c = cells.get(x / cw, y / ch);
        let cover = glyphs[c[3] as usize].0[(y % ch) * cw + x % cw];
        let (text, ground) = match mode {
            0 if dark_text => (rgb([c[0], c[1], c[2], 1.0], |c| c * 0.8), [0.97, 0.97, 0.95, 1.0]),
            // The text covers only a part of the cell, so its color must be brighter.
            0 => {
                let top = c[0].max(c[1]).max(c[2]).max(0.05);
                (rgb([c[0], c[1], c[2], 1.0], |c| c * (0.2 + 0.8 / top)), [0.03, 0.03, 0.04, 1.0])
            }
            1 => (fg, bg),
            _ => ([0.25, 1.0, 0.42, 1.0], [0.01, 0.06, 0.03, 1.0]),
        };
        mix3(ground, text, cover)
    }))
}

fn isometric_tiles(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let size = v.float("tileSize").max(4.0);
    let (hw, hh) = (size * 0.5, size * 0.25);
    let tall = part(v, "height") * size;
    let k = part(v, "contrast");
    let soft = blur(s, size * 0.22);
    // A block is at column `c` and row `r` with the same parity. Its base has the center
    // (c * hw, r * hh). The table has the color of each block, and its height in the fourth
    // value. It starts at column -1 and row -2.
    let columns = (s.w as f32 / hw).ceil() as usize + 4;
    let rows = ((s.h as f32 + 1.5 * tall) / hh).ceil() as usize + 8;
    let blocks = Img::from_fn(columns, rows, |c, r| {
        let mut p = soft.sample((c as f32 - 1.0) * hw, (r as f32 - 2.0) * hh - tall * 0.5);
        p[3] = (lum(p) * tall).round();
        p
    });
    let (left, right) = (1.0 - 0.45 * k, 1.0 - 0.75 * k);
    let trace = |x: f32, y: f32| -> [f32; 4] {
        // The ground lies lower by one half of the largest height, so the picture stays centered.
        let y = y + tall * 0.5;
        let first = (x / hw).floor() as i32;
        let mut best: Option<(f32, [f32; 4])> = None;
        for c in [first, first + 1] {
            let dx = (x - c as f32 * hw).abs() / hw;
            let slope = hh * (1.0 - dx);
            let mut r = ((y + tall + hh) / hh).ceil() as i32;
            if (r - c).rem_euclid(2) != 0 {
                r += 1;
            }
            // From the front to the back: the first block that contains the point hides the rest.
            for _ in 0..(tall / (2.0 * hh)) as i32 + 6 {
                let cy = r as f32 * hh;
                if y > cy + slope {
                    break;
                }
                let p = blocks.at(c + 1, r + 2);
                let top = cy - p[3];
                if y >= top - slope {
                    if best.is_none_or(|b| cy > b.0) {
                        // The faces get darker toward the ground, and the top has a light rim.
                        let deep = ((y - top) / (tall + hh)).clamp(0.0, 1.0);
                        let o = if y <= top + slope {
                            let rim = smoothstep(0.80, 0.98, dx + (y - top).abs() / hh);
                            rgb(p, |c| c * 1.04 + 0.10 * rim)
                        } else if x < c as f32 * hw {
                            rgb(p, |c| c * left * (1.0 - 0.35 * k * deep))
                        } else {
                            rgb(p, |c| c * right * (1.0 - 0.35 * k * deep))
                        };
                        best = Some((cy, o));
                    }
                    break;
                }
                r -= 2;
            }
        }
        best.map_or_else(|| soft.sample(x, y - tall * 0.5), |b| b.1)
    };
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let mut sum = [0.0f32; 4];
        for (a, b) in [(0.125, 0.375), (0.625, 0.125), (0.375, 0.875), (0.875, 0.625)] {
            let p = trace(x as f32 + a, y as f32 + b);
            (0..3).for_each(|i| sum[i] += p[i] * 0.25);
        }
        sum
    }))
}

/// Reads the image outside of its borders as a mirror.
fn mirrored(img: &Img, x: f32, y: f32) -> [f32; 4] {
    let fold = |t: f32, n: usize| {
        let n = n as f32;
        let t = (t + 0.5).rem_euclid(2.0 * n);
        (if t >= n { 2.0 * n - t } else { t }) - 0.5
    };
    img.sample(fold(x, img.w), fold(y, img.h))
}

fn kaleidoscope(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let wedge = std::f32::consts::PI / v.int("segments").clamp(2, 64) as f32;
    let turn = v.float("rotation").to_radians();
    let zoom = part(v, "zoom").max(0.05);
    let (w, h) = (s.w as f32, s.h as f32);
    let (sx, sy) = (part(v, "centerX") * w, part(v, "centerY") * h);
    // A reduction reads a smooth source, or small details flicker.
    let source = if zoom < 1.0 { blur(s, 0.4 / zoom) } else { s.clone() };
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let mut sum = [0.0f32; 4];
        for (a, b) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let (dx, dy) = (x as f32 + a - w * 0.5, y as f32 + b - h * 0.5);
            let r = (dx * dx + dy * dy).sqrt() / zoom;
            let t = (dy.atan2(dx) - turn).rem_euclid(2.0 * wedge);
            // The second half of each segment is the mirror image of the first half.
            let t = if t > wedge { 2.0 * wedge - t } else { t } + turn;
            let (sin, cos) = t.sin_cos();
            let p = mirrored(&source, sx + r * cos - 0.5, sy + r * sin - 0.5);
            (0..4).for_each(|i| sum[i] += p[i] * 0.25);
        }
        sum
    }))
}

fn tiny_planet(s: &Img, v: &Values, _: &FilterContext) -> Out {
    use std::f32::consts::{PI, TAU};
    let (w, h) = (s.w as f32, s.h as f32);
    let turn = v.float("rotation").to_radians();
    let inside = v.bool("insideOut");
    let blend = part(v, "seamBlend").clamp(0.0, 0.5);
    // At a zoom of 100 percent the horizon is at one half of the distance to the border.
    let radius = w.min(h) * 0.25 * part(v, "zoom").max(0.05);
    let mut levels = vec![s.clone()];
    while levels.len() < 7 && levels.last().is_some_and(|l| l.w > 2 && l.h > 2) {
        let next = levels.last().map(|l| shrink(l, 2));
        levels.extend(next);
    }
    // Reads the panorama with a wrap at the left and right side.
    let read = |img: &Img, u: f32, t: f32| {
        let (x, y) = (u * img.w as f32 - 0.5, t * img.h as f32 - 0.5);
        let i = x.floor();
        let f = x - i;
        let col = |k: i32| (i as i32 + k).rem_euclid(img.w as i32) as f32;
        let (a, b) = (img.sample(col(0), y), img.sample(col(1), y));
        std::array::from_fn::<f32, 4, _>(|c| mix(a[c], b[c], f))
    };
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let mut sum = [0.0f32; 4];
        for (a, b) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let (dx, dy) = (x as f32 + a - w * 0.5, y as f32 + b - h * 0.5);
            let r = (dx * dx + dy * dy).sqrt().max(1e-3);
            // The angle from the point under the camera: 0 is the ground, PI is the zenith.
            let polar = 2.0 * (r / radius).atan();
            let t = if inside { polar / PI } else { 1.0 - polar / PI };
            let u = ((dx.atan2(-dy) + turn) / TAU).rem_euclid(1.0);
            // The number of source pixels below one result pixel selects the reduced image.
            let across = w / (TAU * r);
            let along = h / PI * 2.0 / (radius * (1.0 + (r / radius).powi(2)));
            let detail = (across.min(along * 8.0).max(along) * 0.5).max(1.0).log2().min((levels.len() - 1) as f32);
            let near = detail as usize;
            let far = (near + 1).min(levels.len() - 1);
            let get = |u: f32| {
                let p = read(&levels[near], u, t);
                // An enlarged area needs only the full image.
                if detail > 0.0 { mix4(p, read(&levels[far], u, t), detail - near as f32) } else { p }
            };
            let mut p = get(u);
            if u < blend * 0.5 {
                // The first columns fade from the mirror image of the last columns, so the two
                // ends of the panorama meet without a line.
                let k = smoothstep(0.0, 1.0, 0.5 + u / blend);
                p = mix4(get(1.0 - u), p, k);
            } else if 1.0 - u < blend * 0.5 {
                let k = smoothstep(0.0, 1.0, 0.5 + (1.0 - u) / blend);
                p = mix4(get(1.0 - u), p, k);
            }
            (0..4).for_each(|i| sum[i] += p[i] * 0.25);
        }
        sum
    }))
}

fn mix4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| mix(a[i], b[i], t))
}
