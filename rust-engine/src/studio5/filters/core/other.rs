//! The filters of the menus Filter > Other and Filter > Video.

use super::super::registry::{FilterContext, FilterSpec, ParamSpec, Reach, Traits, Unit, Values};
use super::CoreFilter;
use super::conv::{gaussian, gaussian_reach};
use super::img::{Edge, Img, map_color, surface_rows, unpremul};
use super::morph::{Shape, extreme};
use crate::rt_core::raster::Surface;

const MODELS: &[&str] = &["rgb", "hsb", "hsl"];
const SHAPES: &[&str] = &["squareness", "roundness"];

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.other.custom",
            label: "Custom…",
            category: "Other",
            description: "Calculate each pixel from its neighbors with a table of 5 x 5 weights",
            params: &[
                ParamSpec::int("r1c1", "Row 1, Column 1", Unit::None, -999, 999, 0),
                ParamSpec::int("r1c2", "Row 1, Column 2", Unit::None, -999, 999, 0),
                ParamSpec::int("r1c3", "Row 1, Column 3", Unit::None, -999, 999, 0),
                ParamSpec::int("r1c4", "Row 1, Column 4", Unit::None, -999, 999, 0),
                ParamSpec::int("r1c5", "Row 1, Column 5", Unit::None, -999, 999, 0),
                ParamSpec::int("r2c1", "Row 2, Column 1", Unit::None, -999, 999, 0),
                ParamSpec::int("r2c2", "Row 2, Column 2", Unit::None, -999, 999, 0),
                ParamSpec::int("r2c3", "Row 2, Column 3", Unit::None, -999, 999, -1),
                ParamSpec::int("r2c4", "Row 2, Column 4", Unit::None, -999, 999, 0),
                ParamSpec::int("r2c5", "Row 2, Column 5", Unit::None, -999, 999, 0),
                ParamSpec::int("r3c1", "Row 3, Column 1", Unit::None, -999, 999, 0),
                ParamSpec::int("r3c2", "Row 3, Column 2", Unit::None, -999, 999, -1),
                ParamSpec::int("r3c3", "Row 3, Column 3", Unit::None, -999, 999, 5),
                ParamSpec::int("r3c4", "Row 3, Column 4", Unit::None, -999, 999, -1),
                ParamSpec::int("r3c5", "Row 3, Column 5", Unit::None, -999, 999, 0),
                ParamSpec::int("r4c1", "Row 4, Column 1", Unit::None, -999, 999, 0),
                ParamSpec::int("r4c2", "Row 4, Column 2", Unit::None, -999, 999, 0),
                ParamSpec::int("r4c3", "Row 4, Column 3", Unit::None, -999, 999, -1),
                ParamSpec::int("r4c4", "Row 4, Column 4", Unit::None, -999, 999, 0),
                ParamSpec::int("r4c5", "Row 4, Column 5", Unit::None, -999, 999, 0),
                ParamSpec::int("r5c1", "Row 5, Column 1", Unit::None, -999, 999, 0),
                ParamSpec::int("r5c2", "Row 5, Column 2", Unit::None, -999, 999, 0),
                ParamSpec::int("r5c3", "Row 5, Column 3", Unit::None, -999, 999, 0),
                ParamSpec::int("r5c4", "Row 5, Column 4", Unit::None, -999, 999, 0),
                ParamSpec::int("r5c5", "Row 5, Column 5", Unit::None, -999, 999, 0),
                ParamSpec::int("scale", "Scale", Unit::None, 1, 9999, 1),
                ParamSpec::int("offset", "Offset", Unit::None, -9999, 9999, 0),
            ],
            run: custom,
        },
        traits: Traits { lists: &["kernel"], reach: |_| Reach::Pixels(2), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.other.highPass",
            label: "High Pass…",
            category: "Other",
            description: "Keep the detail that is smaller than the radius, on gray",
            params: &[ParamSpec::float("radius", "Radius", Unit::Pixels, 0.1, 1000.0, 4.0)],
            run: |s, v, ctx| {
                // 128 is the gray that has no effect in the light blend modes.
                let mut out = high_pass(&Img::premul(s), v, ctx, 128.0 / 255.0)?.surface();
                out.data.chunks_exact_mut(4).zip(s.data.chunks_exact(4)).for_each(|(o, p)| o[3] = p[3]);
                Ok(out)
            },
        },
        traits: Traits {
            reach: |v| Reach::Pixels(gaussian_reach(v.float("radius"))),
            run_deep: Some(|d, v, ctx| Ok(high_pass(&Img::from_deep(d), v, ctx, 0.5)?.deep())),
            ..Traits::DEFAULT
        },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.other.hsbHsl",
            label: "HSB/HSL…",
            category: "Other",
            description: "Store hue, saturation and brightness or lightness in the three channels, or convert them back",
            params: &[ParamSpec::choice("input", "Input Mode", MODELS, 0), ParamSpec::choice("output", "Row Order", MODELS, 1)],
            run: |s, v, ctx| {
                let (from, to) = (v.choice("input"), v.choice("output"));
                if from == to {
                    return Ok(s.clone_surface());
                }
                map_color(ctx, s, |c, _, _| encode(decode(c, from), to))
            },
        },
        traits: Traits::POINT,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.other.maximum",
            label: "Maximum…",
            category: "Other",
            description: "Replace each value with the largest value in the area, so that bright areas grow",
            params: &[
                ParamSpec::float("radius", "Radius", Unit::Pixels, 0.2, 500.0, 1.0),
                ParamSpec::choice("preserve", "Preserve", SHAPES, 0),
            ],
            run: |s, v, ctx| extreme(ctx, s, v.float("radius"), shape(v), true),
        },
        traits: Traits { reach: |v| Reach::Pixels(v.float("radius").ceil() as u32), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.other.minimum",
            label: "Minimum…",
            category: "Other",
            description: "Replace each value with the smallest value in the area, so that dark areas grow",
            params: &[
                ParamSpec::float("radius", "Radius", Unit::Pixels, 0.2, 500.0, 1.0),
                ParamSpec::choice("preserve", "Preserve", SHAPES, 0),
            ],
            run: |s, v, ctx| extreme(ctx, s, v.float("radius"), shape(v), false),
        },
        traits: Traits { reach: |v| Reach::Pixels(v.float("radius").ceil() as u32), spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.other.offset",
            label: "Offset…",
            category: "Other",
            description: "Move the pixels of the layer",
            params: &[
                ParamSpec::int("horizontal", "Horizontal", Unit::Pixels, -30000, 30000, 100),
                ParamSpec::int("vertical", "Vertical", Unit::Pixels, -30000, 30000, 100),
                ParamSpec::choice("undefinedAreas", "Undefined Areas", &["wrapAround", "repeatEdge", "transparent"], 0),
            ],
            run: offset,
        },
        traits: Traits::DEFAULT,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.video.deInterlace",
            label: "De-Interlace…",
            category: "Video",
            description: "Replace the odd or the even lines of a video picture",
            params: &[
                ParamSpec::choice("eliminate", "Eliminate", &["oddFields", "evenFields"], 0),
                ParamSpec::choice("createBy", "Create New Fields by", &["duplication", "interpolation"], 1),
            ],
            run: de_interlace,
        },
        traits: Traits { reach: |_| Reach::Pixels(1), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.video.ntscColors",
            label: "NTSC Colors",
            category: "Video",
            description: "Reduce the saturation of colors that a television signal cannot carry",
            params: &[],
            run: |s, _, ctx| map_color(ctx, s, |c, _, _| ntsc(c)),
        },
        traits: Traits::POINT,
    },
];

fn shape(v: &Values) -> Shape {
    if v.choice("preserve") == 0 { Shape::Square } else { Shape::Round }
}

fn high_pass(img: &Img, v: &Values, ctx: &FilterContext, gray: f32) -> Result<Img, String> {
    let soft = gaussian(ctx, img, v.float("radius"))?;
    Img::from_rows(ctx, img.w, img.h, |y, row| {
        for ((o, p), q) in row.iter_mut().zip(img.row(y)).zip(soft.row(y)) {
            let (a, b) = (unpremul(*p), unpremul(*q));
            for c in 0..3 {
                let d = gray + a[c] - b[c];
                o[c] = if ctx.hdr { d } else { d.clamp(0.0, 1.0) } * p[3];
            }
            o[3] = p[3];
        }
    })
}

/// Reads the weights from the list `kernel` (25 numbers or 5 rows of 5 numbers) or from the
/// single parameters.
fn weights(v: &Values) -> Result<[i32; 25], String> {
    let mut out = [0; 25];
    let Some(list) = v.list("kernel") else {
        for (i, o) in out.iter_mut().enumerate() {
            *o = v.int(CELLS[i]);
        }
        return Ok(out);
    };
    let bad = || "\"kernel\" must have 25 whole numbers from -999 to 999, or 5 rows with 5 numbers".to_string();
    let rows = list.as_array().ok_or_else(bad)?;
    let flat: Vec<&serde_json::Value> = match rows.len() {
        5 => rows.iter().filter_map(|r| r.as_array()).filter(|r| r.len() == 5).flatten().collect(),
        _ => rows.iter().collect(),
    };
    if flat.len() != 25 {
        return Err(bad());
    }
    for (o, n) in out.iter_mut().zip(flat) {
        *o = n.as_i64().filter(|n| (-999..=999).contains(n)).ok_or_else(bad)? as i32;
    }
    Ok(out)
}

const CELLS: [&str; 25] = [
    "r1c1", "r1c2", "r1c3", "r1c4", "r1c5", "r2c1", "r2c2", "r2c3", "r2c4", "r2c5", "r3c1", "r3c2", "r3c3", "r3c4", "r3c5", "r4c1",
    "r4c2", "r4c3", "r4c4", "r4c5", "r5c1", "r5c2", "r5c3", "r5c4", "r5c5",
];

fn custom(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let k = weights(v)?;
    let list: Vec<(i32, i32, i32)> =
        k.iter().enumerate().filter(|(_, k)| **k != 0).map(|(i, k)| (i as i32 % 5 - 2, i as i32 / 5 - 2, *k)).collect();
    let (scale, add) = (v.int("scale") as f32, v.int("offset") as f32);
    let (w, h) = (s.w as usize, s.h as usize);
    surface_rows(ctx, w, h, |y, row| {
        let own = &s.data[y * w * 4..(y + 1) * w * 4];
        let mut sums = vec![[0i32; 3]; w];
        for &(dx, dy, k) in &list {
            let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
            let line = &s.data[sy * w * 4..(sy + 1) * w * 4];
            for (x, sum) in sums.iter_mut().enumerate() {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize * 4;
                // A transparent neighbor has no color, so it counts as the pixel itself.
                let q = if line[sx + 3] == 0 { &own[x * 4..x * 4 + 4] } else { &line[sx..sx + 4] };
                for c in 0..3 {
                    sum[c] += k * q[c] as i32;
                }
            }
        }
        for ((o, p), sum) in row.chunks_exact_mut(4).zip(own.chunks_exact(4)).zip(&sums) {
            for c in 0..3 {
                o[c] = (sum[c] as f32 / scale + add + 0.5).clamp(0.0, 255.0) as u8;
            }
            o[3] = p[3];
        }
    })
}

fn offset(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (dx, dy) = (v.float("horizontal").round() as i64, v.float("vertical").round() as i64);
    let edge = [Edge::Wrap, Edge::Repeat, Edge::Transparent][v.choice("undefinedAreas")];
    let (w, h) = (s.w as usize, s.h as usize);
    let columns: Vec<Option<usize>> = (0..w as i64).map(|x| edge.index(x - dx, w)).collect();
    surface_rows(ctx, w, h, |y, row| {
        let Some(sy) = edge.index(y as i64 - dy, h) else { return };
        let line = &s.data[sy * w * 4..(sy + 1) * w * 4];
        for (o, x) in row.chunks_exact_mut(4).zip(&columns) {
            if let Some(x) = x {
                o.copy_from_slice(&line[x * 4..x * 4 + 4]);
            }
        }
    })
}

/// Hue, saturation and brightness (`model` 1) or lightness (`model` 2) from RGB.
fn encode(c: [f32; 3], model: usize) -> [f32; 3] {
    let [r, g, b] = c;
    if model == 0 {
        return c;
    }
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let d = hi - lo;
    let hue = if d <= 0.0 {
        0.0
    } else if hi == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if hi == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    let light = (hi + lo) / 2.0;
    if model == 1 {
        [hue, if hi > 0.0 { d / hi } else { 0.0 }, hi]
    } else {
        let room = 1.0 - (2.0 * light - 1.0).abs();
        [hue, if room > 1e-6 { (d / room).min(1.0) } else { 0.0 }, light]
    }
}

/// The inverse of [`encode`].
fn decode(c: [f32; 3], model: usize) -> [f32; 3] {
    let [h, s, v] = c;
    if model == 0 {
        return c;
    }
    let (chroma, low) = if model == 1 {
        (v * s, v - v * s)
    } else {
        let d = (1.0 - (2.0 * v - 1.0).abs()) * s;
        (d, v - d / 2.0)
    };
    // Each primary color has its full value for 120 degrees around its place on the wheel, and
    // then goes down in 60 degrees.
    let at = |place: f32| {
        let d = (h * 6.0 - place + 3.0).rem_euclid(6.0) - 3.0;
        (low + chroma * (2.0 - d.abs()).clamp(0.0, 1.0)).clamp(0.0, 1.0)
    };
    [at(0.0), at(2.0), at(4.0)]
}

fn de_interlace(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let top = ctx.frame_for(w, h).y.round() as i64;
    // The first line of the canvas has the number 1, so it is odd.
    let remove = v.choice("eliminate") as i64;
    let mix = v.choice("createBy") == 1;
    surface_rows(ctx, w, h, |y, row| {
        let line = |y: usize| &s.data[y * w * 4..(y + 1) * w * 4];
        if (y as i64 + top).rem_euclid(2) != remove {
            row.copy_from_slice(line(y));
            return;
        }
        // At the border, only one neighbor exists.
        let up = if y > 0 { y - 1 } else { (y + 1).min(h - 1) };
        let down = if y + 1 < h { y + 1 } else { up };
        let (a, b) = (line(up), line(if mix { down } else { up }));
        for ((o, a), b) in row.chunks_exact_mut(4).zip(a.chunks_exact(4)).zip(b.chunks_exact(4)) {
            let sum = a[3] as u32 + b[3] as u32;
            for c in 0..3 {
                o[c] = if sum > 0 { ((a[c] as u32 * a[3] as u32 + b[c] as u32 * b[3] as u32 + sum / 2) / sum) as u8 } else { 0 };
            }
            o[3] = sum.div_ceil(2) as u8;
        }
    })
}

/// Moves a color toward its gray until the color signal and the complete signal are inside the
/// limits of an NTSC transmitter: 50 and 110 IRE, with black at 7.5 IRE.
fn ntsc(c: [f32; 3]) -> [f32; 3] {
    const COLOR: f32 = 50.0 / 92.5;
    const TOTAL: f32 = (110.0 - 7.5) / 92.5;
    let [r, g, b] = c;
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let i = 0.596 * r - 0.274 * g - 0.322 * b;
    let q = 0.211 * r - 0.523 * g + 0.312 * b;
    let size = i.hypot(q);
    if size <= COLOR && y + size <= TOTAL {
        return c;
    }
    let k = (COLOR / size).min((TOTAL - y) / size).clamp(0.0, 1.0);
    c.map(|v| y + (v - y) * k)
}

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::super::img::surface_from;
    use super::super::random::hash;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::{Value, json};

    fn run(id: &str, s: &Surface, p: Value) -> Surface {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p).unwrap(), &FilterContext::default()).unwrap()
    }

    fn picture(w: usize, h: usize) -> Surface {
        surface_from(w, h, (0..w * h).flat_map(|i| [0, 1, 2].map(|c| (hash(&[i as i32, c]) >> 24) as u8).into_iter().chain([255])).collect())
    }

    #[test]
    fn the_custom_filter_applies_weights_scale_and_offset() {
        let s = picture(9, 7);
        let mut k = vec![0; 25];
        k[12] = 2;
        k[4] = -1;
        let out = run("filter.other.custom", &s, json!({"kernel": k, "scale": 2, "offset": 10}));
        for (x, y) in (0..7u32).flat_map(|y| (0..9u32).map(move |x| (x, y))) {
            let far = s.get_pixel((x + 2).min(8), y.saturating_sub(2)).g as f32;
            let want = ((2.0 * s.get_pixel(x, y).g as f32 - far) / 2.0 + 10.5).clamp(0.0, 255.0) as u8;
            assert_eq!(out.get_pixel(x, y).g, want, "{x},{y}");
        }
        let one = json!({"r2c3": 0, "r3c2": 0, "r3c4": 0, "r4c3": 0, "r3c3": 1});
        assert_eq!(run("filter.other.custom", &s, one).data, s.data);
        let f = find("filter.other.custom").unwrap();
        for bad in [json!({"kernel": [1, 2]}), json!({"kernel": 3}), json!({"kernel": vec![1000; 25]})] {
            assert!(f.values(&bad).and_then(|v| (f.run)(&s, &v, &FilterContext::default())).is_err());
        }
    }

    #[test]
    fn the_high_pass_filter_is_the_difference_to_the_blur() {
        let s = picture(40, 30);
        let soft = run("filter.blur.gaussianBlur", &s, json!({"radius": 4}));
        let out = run("filter.other.highPass", &s, json!({}));
        for i in (0..s.data.len()).filter(|i| i % 4 != 3) {
            let want = (s.data[i] as i32 - soft.data[i] as i32 + 128).clamp(0, 255);
            assert!((out.data[i] as i32 - want).abs() <= 1);
        }
        let flat = Surface::new(9, 9, Rgba8::new(200, 10, 90, 255));
        assert_eq!(run("filter.other.highPass", &flat, json!({"radius": 30})).get_pixel(4, 4), Rgba8::new(128, 128, 128, 255));
    }

    #[test]
    fn the_offset_moves_wraps_and_repeats() {
        let s = picture(10, 6);
        let wrap = run("filter.other.offset", &s, json!({"horizontal": 3, "vertical": -2}));
        assert_eq!(wrap.get_pixel(3, 0), s.get_pixel(0, 2));
        assert_eq!(wrap.get_pixel(0, 5), s.get_pixel(7, 1));
        let back = run("filter.other.offset", &wrap, json!({"horizontal": -3, "vertical": 2}));
        assert_eq!(back.data, s.data);
        let rep = run("filter.other.offset", &s, json!({"horizontal": 3, "vertical": 0, "undefinedAreas": "repeatEdge"}));
        assert_eq!((rep.get_pixel(0, 1), rep.get_pixel(5, 1)), (s.get_pixel(0, 1), s.get_pixel(2, 1)));
        let none = run("filter.other.offset", &s, json!({"horizontal": 3, "vertical": 0, "undefinedAreas": "transparent"}));
        assert_eq!((none.get_pixel(2, 1).a, none.get_pixel(3, 1)), (0, s.get_pixel(0, 1)));
        assert!(run("filter.other.offset", &s, json!({"horizontal": 30000, "undefinedAreas": "transparent"})).data.iter().all(|v| *v == 0));
    }

    #[test]
    fn hue_models_have_known_values_and_an_inverse() {
        let px = |c: [u8; 3]| Surface::new(1, 1, Rgba8::new(c[0], c[1], c[2], 255));
        let get = |s: &Surface| [s.data[0], s.data[1], s.data[2]];
        for (rgb, hsb, hsl) in [
            ([255, 0, 0], [0, 255, 255], [0, 255, 128]),
            ([0, 255, 0], [85, 255, 255], [85, 255, 128]),
            ([0, 0, 255], [170, 255, 255], [170, 255, 128]),
            ([255, 255, 0], [43, 255, 255], [43, 255, 128]),
            ([90, 90, 90], [0, 0, 90], [0, 0, 90]),
        ] {
            assert_eq!(get(&run("filter.other.hsbHsl", &px(rgb), json!({}))), hsb);
            assert_eq!(get(&run("filter.other.hsbHsl", &px(rgb), json!({"output": "hsl"}))), hsl);
        }
        for i in 0..4000 {
            let c = [0, 1, 2].map(|k| (hash(&[i, k]) >> 8) as f32 / 16_777_216.0);
            for model in 1..3 {
                let back = decode(encode(c, model), model);
                assert!((0..3).all(|k| (back[k] - c[k]).abs() < 1e-4), "{c:?} {back:?}");
            }
        }
    }

    #[test]
    fn video_filters_replace_lines_and_limit_colors() {
        let s = picture(5, 6);
        let odd = run("filter.video.deInterlace", &s, json!({"createBy": "duplication"}));
        assert_eq!((odd.get_pixel(2, 1), odd.get_pixel(2, 2)), (s.get_pixel(2, 1), s.get_pixel(2, 1)));
        let even = run("filter.video.deInterlace", &s, json!({"eliminate": "evenFields"}));
        let mean = (s.get_pixel(2, 0).r as u32 + s.get_pixel(2, 2).r as u32).div_ceil(2) as u8;
        assert_eq!((even.get_pixel(2, 0), even.get_pixel(2, 1).r), (s.get_pixel(2, 0), mean));
        let c = ntsc([1.0, 1.0, 0.0]);
        assert!(c[2] > 0.3 && (0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2] - 0.886).abs() < 1e-4, "{c:?}");
        assert_eq!(ntsc([0.5, 0.45, 0.4]), [0.5, 0.45, 0.4]);
    }
}
