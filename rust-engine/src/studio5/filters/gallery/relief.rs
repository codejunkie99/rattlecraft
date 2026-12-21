//! Height fields with light, and the generators for the surface textures.

use super::buf::{Plane, blur, luma, load, smoothstep};
use super::noise::{fbm, rnd, simplex, value};
use crate::rt_core::raster::Surface;
use crate::studio5::filters::registry::{FilterContext, Values};

/// The options for the light direction. The light comes from this side of the image.
pub const LIGHTS: &[&str] = &["Bottom", "Bottom Left", "Left", "Top Left", "Top", "Top Right", "Right", "Bottom Right"];

/// The unit vector to the light in image coordinates (y points down).
pub fn light(option: usize) -> (f32, f32) {
    const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
    [(0.0, 1.0), (-D, D), (-1.0, 0.0), (-D, -D), (0.0, -1.0), (D, -D), (1.0, 0.0), (D, D)][option % 8]
}

/// Lights a height field. A flat area gives 0, a slope that faces the light gives up to 0.4,
/// and a slope that faces away gives down to -0.7. `depth` is the height of 1.0 in pixels.
pub fn shade(height: &Plane, depth: f32, to_light: (f32, f32)) -> Plane {
    const ELEVATION: f32 = std::f32::consts::FRAC_1_SQRT_2;
    Plane::from_fn(height.w, height.h, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let dx = (height.at(x + 1, y) - height.at(x - 1, y)) * 0.5 * depth;
        let dy = (height.at(x, y + 1) - height.at(x, y - 1)) * 0.5 * depth;
        let len = (1.0 + dx * dx + dy * dy).sqrt();
        // The surface normal is (-dx, -dy, 1) / len.
        ((-dx * to_light.0 - dy * to_light.1) * ELEVATION + ELEVATION) / len - ELEVATION
    })
}

pub const TEXTURES: &[&str] = &["Brick", "Burlap", "Canvas", "Sandstone", "Loaded"];
pub const GLASS: &[&str] = &["Blocks", "Canvas", "Frosted", "Tiny Lens", "Loaded"];

/// The parameters `texture`, `scaling`, `relief`, `lightDirection` and `invert` of a filter.
pub struct Texture {
    pub height: Plane,
    pub light: (f32, f32),
}

/// Makes the height field that the texture parameters describe, from 0 to 1.
pub fn texture(w: usize, h: usize, v: &Values, cx: &FilterContext) -> Result<Texture, String> {
    let scale = (v.float("scaling") / 100.0).clamp(0.05, 20.0);
    let invert = v.bool("invert");
    let height = match v.choice("texture") {
        4 => loaded(w, h, scale, cx)?,
        kind => {
            let f = [brick, burlap, canvas, sandstone][kind.min(3)];
            Plane::from_fn(w, h, |x, y| f(x as f32 / scale, y as f32 / scale, cx.seed))
        }
    };
    let height = if invert { height.map(|v| 1.0 - v) } else { height };
    Ok(Texture { height, light: light(v.choice("lightDirection")) })
}

/// The brightness of the texture image in the filter context, repeated over the area.
pub fn loaded(w: usize, h: usize, scale: f32, cx: &FilterContext) -> Result<Plane, String> {
    let map: &Surface = cx.map.ok_or("The texture `Loaded` needs a texture image")?;
    let tone = luma(&load(map));
    // A strong reduction needs a smooth source, or the texture becomes noise.
    let tone = if scale < 1.0 { blur(&tone, 0.45 / scale - 0.25) } else { tone };
    let (tw, th) = (tone.w as i32, tone.h as i32);
    Ok(Plane::from_fn(w, h, |x, y| {
        let (u, v) = ((x as f32 + 0.5) / scale - 0.5, (y as f32 + 0.5) / scale - 0.5);
        let (uf, vf) = (u.floor(), v.floor());
        let (fx, fy) = (u - uf, v - vf);
        let at = |i: i32, j: i32| tone.get((uf as i32 + i).rem_euclid(tw) as usize, (vf as i32 + j).rem_euclid(th) as usize);
        (at(0, 0) * (1.0 - fx) + at(1, 0) * fx) * (1.0 - fy) + (at(0, 1) * (1.0 - fx) + at(1, 1) * fx) * fy
    }))
}

/// Two sets of threads that go over and under each other. `pitch` is the distance between
/// threads, `loose` the amount of irregular threads and gaps.
fn weave(x: f32, y: f32, pitch: f32, loose: f32, seed: u32) -> f32 {
    use std::f32::consts::PI;
    // Threads are never perfectly straight.
    let x = x + simplex(x * 0.011, y * 0.031, seed) * pitch * loose;
    let y = y + simplex(x * 0.031, y * 0.011, seed ^ 77) * pitch * loose;
    let (u, v) = (x / pitch, y / pitch);
    let (i, j) = (u.floor(), v.floor());
    let thread = |t: f32, line: f32, salt: u32| {
        let width = 1.0 - loose * (0.25 + 0.75 * rnd(line as i32, 0, seed ^ salt));
        let d = (t - t.floor() - 0.5) * 2.0 / width;
        (1.0 - d * d).max(0.0).sqrt() * (1.0 - loose * 0.5 * rnd(line as i32, 1, seed ^ salt))
    };
    let warp = thread(u, i, 11) * (0.62 + 0.38 * (PI * (v - 0.5) + PI * i).cos());
    let weft = thread(v, j, 23) * (0.62 - 0.38 * (PI * (u - 0.5) + PI * j).cos());
    // Short fibers along each thread.
    let fiber = if warp > weft { value(x * 1.3, y * 0.35, seed ^ 5) } else { value(x * 0.35, y * 1.3, seed ^ 6) };
    (warp.max(weft) * (0.85 + 0.3 * loose * (fiber - 0.5) + 0.12 * (fiber - 0.5))).clamp(0.0, 1.0)
}

pub fn canvas(x: f32, y: f32, seed: u32) -> f32 {
    weave(x, y, 5.0, 0.12, seed)
}

pub fn burlap(x: f32, y: f32, seed: u32) -> f32 {
    weave(x, y, 8.5, 0.42, seed ^ 0x33)
}

pub fn brick(x: f32, y: f32, seed: u32) -> f32 {
    const W: f32 = 38.0;
    const H: f32 = 15.0;
    // Rough edges: the outline of each brick moves by a part of a pixel.
    let x = x + simplex(x * 0.16, y * 0.16, seed) * 0.8;
    let y = y + simplex(x * 0.16 + 40.0, y * 0.16, seed) * 0.8;
    let row = (y / H).floor();
    let shift = if (row as i32).rem_euclid(2) == 0 { 0.0 } else { W * 0.5 };
    let col = ((x + shift) / W).floor();
    let u = (x + shift) - col * W;
    let v = y - row * H;
    let edge = u.min(W - u).min(v).min(H - v);
    let body = smoothstep(0.7, 2.6, edge);
    let clay = 0.78 + 0.12 * rnd(col as i32, row as i32, seed) + 0.16 * fbm(x * 0.22, y * 0.22, 3, seed ^ 9);
    let mortar = 0.18 + 0.10 * simplex(x * 0.4, y * 0.4, seed ^ 4);
    (mortar + (clay - mortar) * body).clamp(0.0, 1.0)
}

pub fn sandstone(x: f32, y: f32, seed: u32) -> f32 {
    let coarse = fbm(x * 0.075, y * 0.09, 3, seed ^ 0x51);
    let grain = fbm(x * 0.42, y * 0.42, 2, seed ^ 0x52);
    // Pits: only the low part of the noise makes a hole.
    let pit = (simplex(x * 0.21, y * 0.21, seed ^ 0x53) - 0.25).max(0.0);
    (0.56 + 0.22 * coarse + 0.30 * grain - 0.55 * pit).clamp(0.0, 1.0)
}

/// The surface of the glass for the Glass filter.
pub fn glass(kind: usize, w: usize, h: usize, scale: f32, cx: &FilterContext) -> Result<Plane, String> {
    let seed = cx.seed;
    Ok(match kind {
        0 => Plane::from_fn(w, h, |x, y| lens(x as f32 / scale, y as f32 / scale, 42.0, 5)),
        1 => Plane::from_fn(w, h, |x, y| canvas(x as f32 / scale, y as f32 / scale, seed)),
        2 => Plane::from_fn(w, h, |x, y| {
            let (x, y) = (x as f32 / scale, y as f32 / scale);
            0.5 + 0.5 * (0.75 * simplex(x * 0.19, y * 0.19, seed) + 0.45 * simplex(x * 0.41, y * 0.41, seed ^ 3))
        }),
        3 => Plane::from_fn(w, h, |x, y| lens(x as f32 / scale, y as f32 / scale, 10.0, 1)),
        _ => loaded(w, h, scale, cx)?,
    })
}

/// A grid of pillows. `flat` = 1 gives round lenses. A higher number gives flat blocks with
/// steep edges.
fn lens(x: f32, y: f32, size: f32, flat: i32) -> f32 {
    let u = (x / size - (x / size).floor() - 0.5) * 2.0;
    let v = (y / size - (y / size).floor() - 0.5) * 2.0;
    (1.0 - (u * u).powi(flat)).max(0.0) * (1.0 - (v * v).powi(flat)).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_side_of_a_bump_is_bright() {
        let bump = Plane::from_fn(41, 41, |x, y| {
            let d2 = (x as f32 - 20.0).powi(2) + (y as f32 - 20.0).powi(2);
            (-d2 / 60.0).exp()
        });
        for (i, name) in LIGHTS.iter().enumerate() {
            let l = light(i);
            let s = shade(&bump, 8.0, l);
            let at = |k: f32| s.at((20.0 + l.0 * k).round() as i32, (20.0 + l.1 * k).round() as i32);
            assert!(at(6.0) > 0.1 && at(-6.0) < -0.1, "{name}: {} {}", at(6.0), at(-6.0));
            assert!(s.at(20, 20).abs() < 1e-4 && s.at(0, 0).abs() < 1e-3, "{name}: flat areas do not change");
        }
        assert_eq!(light(LIGHTS.iter().position(|n| *n == "Top").unwrap()), (0.0, -1.0));
    }

    #[test]
    fn textures_use_the_full_height_and_differ() {
        let make = |f: fn(f32, f32, u32) -> f32| Plane::from_fn(160, 160, |x, y| f(x as f32, y as f32, 1));
        let all = [make(brick), make(burlap), make(canvas), make(sandstone)];
        for (i, p) in all.iter().enumerate() {
            let (lo, hi) = p.v.iter().fold((f32::MAX, f32::MIN), |r, v| (r.0.min(*v), r.1.max(*v)));
            assert!(lo >= 0.0 && hi <= 1.0 && hi - lo > 0.45, "texture {i}: {lo} {hi}");
            for q in &all[i + 1..] {
                let diff = p.v.iter().zip(&q.v).map(|(a, b)| (a - b).abs()).sum::<f32>() / p.v.len() as f32;
                assert!(diff > 0.05);
            }
        }
    }
}
