//! Texture filters: Craquelure to Texturizer.

use super::buf::{Img, Plane, blur, contrast, lum, luma, mix, mix3, rgb, shrink, smoothstep};
use super::cells::Cells;
use super::noise::{covered, fbm, normal, rnd, simplex, smooth_noise, strokes, uniform};
use super::relief::{light, shade, texture};
use super::{INVERT, SCALING, inks, level, light_param, px, texture_param};
use crate::studio5::filters::registry::{FilterContext, ParamSpec, Values};

type Out = Result<Img, String>;

const GRAINS: &[&str] = &["Regular", "Soft", "Sprinkles", "Clumped", "Contrasty", "Enlarged", "Stippled", "Horizontal", "Vertical", "Speckle"];

filters! { "Texture";
    "filter.texture.craquelure", "Craquelure…", recolored(craquelure),
        "Fine cracks in a layer of plaster. The cracks bend along the contours of the image.",
        [px("crackSpacing", "Crack Spacing", 2, 100, 15), level("crackDepth", "Crack Depth", 0, 10, 6), level("crackBrightness", "Crack Brightness", 0, 10, 9)];
    "filter.texture.grain", "Grain…", recolored(grain),
        "Ten types of grain. Sprinkles use the background color, and Stippled uses the foreground color.",
        [level("intensity", "Intensity", 0, 100, 40), level("contrast", "Contrast", 0, 100, 50), ParamSpec::choice("grainType", "Grain Type", GRAINS, 0)];
    "filter.texture.mosaicTiles", "Mosaic Tiles…", recolored(mosaic_tiles),
        "Small irregular tiles with grout between them.",
        [px("tileSize", "Tile Size", 2, 100, 12), px("groutWidth", "Grout Width", 1, 15, 3), level("lightenGrout", "Lighten Grout", 0, 10, 9)];
    "filter.texture.patchwork", "Patchwork…", recolored(patchwork),
        "Squares with the mean color of their area. The squares have different heights.",
        [px("squareSize", "Square Size", 0, 10, 4), level("relief", "Relief", 0, 25, 8)];
    "filter.texture.stainedGlass", "Stained Glass…", recolored(stained_glass),
        "Glass cells of one color with borders in the foreground color. Light comes from the center.",
        [px("cellSize", "Cell Size", 2, 50, 10), px("borderThickness", "Border Thickness", 1, 20, 4), level("lightIntensity", "Light Intensity", 0, 10, 3)];
    "filter.texture.texturizer", "Texturizer…", recolored(texturizer),
        "Brick, burlap, canvas, sandstone or a loaded texture on the surface of the image.",
        [texture_param(2), SCALING, level("relief", "Relief", 0, 50, 4), light_param(4), INVERT];
}

fn craquelure(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let space = v.float("crackSpacing").max(2.0);
    let depth = v.float("crackDepth") / 10.0;
    let bright = v.float("crackBrightness") / 10.0;
    let cells = Cells::new(s.w, s.h, space, 1.0, cx.seed);
    let tone = blur(&luma(s), 1.0 + space * 0.12);
    let width = 0.7 + space * 0.045;
    // The height of the plaster: 0 at the bottom of a crack, 1 on the surface.
    let height = Plane::from_fn(s.w, s.h, |x, y| {
        let (xf, yf) = (x as f32, y as f32);
        // The tone of the image moves the pattern, so cracks bend at the contours.
        let bend = (tone.get(x, y) - 0.5) * space * 0.55;
        let u = xf + bend + simplex(xf * 0.9 / space, yf * 0.9 / space, cx.seed ^ 3) * space * 0.30;
        let w = yf + bend + simplex(xf * 0.9 / space + 31.0, yf * 0.9 / space, cx.seed ^ 3) * space * 0.30;
        let (id, d, other) = cells.border(u, w);
        // Each crack has its own width, and some cracks stay closed.
        let own = rnd(id.min(other) as i32, id.max(other) as i32, cx.seed ^ 5);
        let wide = width * (0.45 + 1.1 * own);
        smoothstep(wide * 0.15, wide + 0.9, d)
    });
    let shine = shade(&height, 0.6 + depth * 3.4, light(3));
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let crack = 1.0 - height.get(x, y);
        let dark = 1.0 - crack * depth.max(0.12) * (0.95 - 0.72 * bright);
        let bumps = 0.05 * depth * fbm(x as f32 * 0.21, y as f32 * 0.21, 2, cx.seed ^ 8);
        rgb(s.get(x, y), |c| (c + shine.get(x, y) * (0.25 + 0.55 * depth) * (0.4 + 0.6 * c) + bumps * c) * dark)
    }))
}

fn grain(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let k = v.float("intensity") / 100.0;
    let c = (v.float("contrast") - 50.0) / 50.0;
    let c = if c < 0.0 { c * 0.8 } else { c * 1.6 };
    let kind = v.choice("grainType");
    let (ink, paper) = inks(cx);
    let (w, h, seed) = (s.w, s.h, cx.seed);
    let bent = |p: [f32; 4]| rgb(p, |x| contrast(x, 0.5, c));
    // Three noise values make colored grain. A common part keeps the colors quiet.
    let color_noise = |x: usize, y: usize| {
        let (x, y) = (x as i32, y as i32);
        let all = normal(x, y, seed);
        [0u32, 1, 2].map(|i| all * 0.75 + normal(x, y, seed ^ (17 + i)) * 0.65)
    };
    Ok(match kind {
        0 | 4 => Img::from_fn(w, h, |x, y| {
            let n = color_noise(x, y);
            let mut p = s.get(x, y);
            if kind == 4 {
                p = rgb(p, |x| contrast(x, 0.5, 0.35 + 0.65 * k));
            }
            let amount = k * if kind == 4 { 0.42 } else { 0.26 };
            bent([p[0] + n[0] * amount, p[1] + n[1] * amount, p[2] + n[2] * amount, p[3]])
        }),
        1 => {
            let soft = smooth_noise(w, h, 0.9, seed);
            s.zip(&soft, |p, n| bent(rgb(p, |c| c + n * k * 0.20 * (1.0 - 0.5 * c))))
        }
        2 => {
            let dots = smooth_noise(w, h, 0.55, seed);
            s.zip(&dots, |p, n| mix3(bent(p), paper, covered(uniform(n), k * 0.55, 0.03)))
        }
        3 => {
            let clump = smooth_noise(w, h, 1.7, seed);
            let fine = smooth_noise(w, h, 0.6, seed ^ 2);
            Img::from_fn(w, h, |x, y| {
                // The cube makes few strong clumps instead of an even noise.
                let n = clump.get(x, y);
                let n = (n * n * n * 0.35 + fine.get(x, y) * 0.35).clamp(-2.5, 2.5);
                bent(rgb(s.get(x, y), |c| c + n * k * 0.34))
            })
        }
        5 => {
            let big = smooth_noise(w, h, 1.9, seed);
            let tint = smooth_noise(w, h, 1.9, seed ^ 6);
            Img::from_fn(w, h, |x, y| {
                let (n, t) = (big.get(x, y), tint.get(x, y));
                let p = s.get(x, y);
                bent([p[0] + (n + t * 0.5) * k * 0.26, p[1] + n * k * 0.26, p[2] + (n - t * 0.5) * k * 0.26, p[3]])
            })
        }
        6 => {
            let dots = smooth_noise(w, h, 0.65, seed);
            s.zip(&dots, |p, n| {
                let p = bent(p);
                // More dots in the dark areas, as in a stipple drawing.
                mix3(p, ink, covered(uniform(n), (1.0 - lum(p)) * k * 1.3, 0.04))
            })
        }
        7 | 8 => {
            let dir = if kind == 7 { (1.0, 0.0) } else { (0.0, 1.0) };
            let long = strokes(w, h, dir, 70.0, 1.0, seed);
            let short = strokes(w, h, dir, 18.0, 0.8, seed ^ 3);
            Img::from_fn(w, h, |x, y| {
                let n = (long.get(x, y) - 0.5) * 1.2 + (short.get(x, y) - 0.5) * 0.8;
                bent(rgb(s.get(x, y), |c| c + n * k * 0.75))
            })
        }
        _ => {
            let dots = smooth_noise(w, h, 0.7, seed);
            s.zip(&dots, |p, n| {
                // Dark speckles in the shadows and light speckles in the highlights.
                let u = uniform(n);
                let l = lum(p);
                let dark = covered(u, (1.0 - l) * k * 0.55, 0.03);
                let pale = covered(1.0 - u, l * k * 0.55, 0.03);
                bent(rgb(p, |c| {
                    let c = c * (1.0 - 0.85 * dark);
                    c + (1.0 - c) * pale * 0.85
                }))
            })
        }
    })
}

fn mosaic_tiles(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let size = v.float("tileSize").max(2.0);
    let grout = v.float("groutWidth").max(0.5).min(size * 0.8);
    let pale = v.float("lightenGrout") / 10.0;
    // The distance to the nearest border of the tile, and the number of the tile.
    let place = |x: usize, y: usize| {
        let (xf, yf) = (x as f32, y as f32);
        // The lines of the grid are not straight, and each tile has its own size.
        let u = xf / size + 0.22 * simplex(xf * 0.42 / size, yf * 0.42 / size, cx.seed);
        let w = yf / size + 0.22 * simplex(xf * 0.42 / size + 50.0, yf * 0.42 / size, cx.seed);
        let (i, j) = (u.floor(), w.floor());
        let (a, b) = (u - i, w - j);
        let own = |k: u32| 0.10 * rnd(i as i32, j as i32, cx.seed ^ k);
        let d = (a - own(1)).min(1.0 - own(2) - a).min(b - own(3)).min(1.0 - own(4) - b) * size;
        (d, rnd(i as i32, j as i32, cx.seed ^ 9))
    };
    let edge = Img::from_fn(s.w, s.h, |x, y| {
        let (d, own) = place(x, y);
        let body = smoothstep(grout * 0.5 - 0.6, grout * 0.5 + 0.9, d);
        [body, own, 0.0, 0.0]
    });
    let height = edge.map(|e| e[0]);
    let shine = shade(&height, 1.4 + grout * 0.25, light(3));
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let e = edge.get(x, y);
        let p = s.get(x, y);
        let l = shine.get(x, y);
        let tile = rgb(p, |c| c * (0.93 + 0.14 * e[1]) + l * 0.55);
        let sand = 0.94 + 0.12 * rnd(x as i32, y as i32, cx.seed ^ 4);
        let joint = rgb(p, |c| mix(c * 0.28, c * 0.62 + 0.30, pale) * sand + l * 0.3);
        mix3(joint, tile, e[0])
    }))
}

fn patchwork(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let size = (3.0 + v.float("squareSize").max(0.0) * 2.0).round() as usize;
    let relief = v.float("relief") / 25.0;
    let mean = shrink(s, size);
    let height = Plane::from_fn(mean.w, mean.h, |i, j| 0.55 * rnd(i as i32, j as i32, cx.seed) + 0.45 * lum(mean.get(i, j)));
    let bevel = (size as f32 * 0.12).max(1.0);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let (i, j) = (x / size, y / size);
        let (u, w) = ((x % size) as f32 + 0.5, (y % size) as f32 + 0.5);
        let z = height.get(i, j);
        let (ii, jj) = (i as i32, j as i32);
        // Each side shows the height difference to its neighbor. The light is at the top left.
        let side = |d: f32, di: i32, dj: i32| {
            let step = z - height.at(ii + di, jj + dj);
            (1.0 - d / bevel).max(0.0) * (0.22 + step * 1.6)
        };
        let far = size as f32;
        let lit = side(u, -1, 0) + side(w, 0, -1) - side(far - u, 1, 0) - side(far - w, 0, 1);
        let lift = (z - 0.5) * 0.25;
        // The threads of the fabric.
        let weave = 0.035 * (((x + y) % 2) as f32 - 0.5);
        rgb(mean.get(i, j), |c| c * (1.0 + (lift + weave) * relief * 1.4) + lit * relief * 0.62)
    }))
}

fn stained_glass(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let size = v.float("cellSize").max(2.0) * 1.6;
    let border = v.float("borderThickness").max(0.6);
    let shine = v.float("lightIntensity") / 10.0;
    let cells = Cells::new(s.w, s.h, size, 0.85, cx.seed);
    // The cell number fits in f32 without an error: there are fewer than 2^24 cells.
    let map = Img::from_fn(s.w, s.h, |x, y| {
        let (id, d, _) = cells.border(x as f32, y as f32);
        [id as f32, d, 0.0, 0.0]
    });
    let mut sums = vec![[0.0f64; 4]; cells.len()];
    for (m, p) in map.v.iter().zip(&s.v) {
        let c = &mut sums[m[0] as usize];
        for i in 0..3 {
            c[i] += p[i] as f64;
        }
        c[3] += 1.0;
    }
    let (lead, _) = inks(cx);
    let (cxp, cyp) = (s.w as f32 * 0.5, s.h as f32 * 0.5);
    let reach = (cxp * cxp + cyp * cyp).max(1.0);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let m = map.get(x, y);
        let c = sums[m[0] as usize];
        let k = 1.0 / c[3].max(1.0);
        let glass = [(c[0] * k) as f32, (c[1] * k) as f32, (c[2] * k) as f32, 1.0];
        let (dx, dy) = (x as f32 - cxp, y as f32 - cyp);
        let center = 1.0 - (dx * dx + dy * dy) / reach;
        // The glass is thicker near the lead, so less light goes through.
        let thick = 0.86 + 0.14 * smoothstep(0.0, size * 0.35, m[1] - border * 0.5);
        let light = (1.0 + shine * (1.5 * center * center - 0.25)) * thick;
        let glass = rgb(glass, |c| c * light + (c * light - 1.0).max(0.0) * 0.4);
        let round = (m[1] / (border * 0.5)).min(1.0);
        let lead = rgb(lead, |c| c + 0.10 * (1.0 - round * round));
        mix3(lead, glass, smoothstep(border * 0.5 - 0.6, border * 0.5 + 0.6, m[1]))
    }))
}

fn texturizer(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let t = texture(s.w, s.h, v, cx)?;
    let relief = v.float("relief");
    let shine = shade(&t.height, relief * 0.32, t.light);
    Ok(s.zip(&shine, |p, l| rgb(p, |c| c + l * (0.30 + 0.70 * c))))
}
