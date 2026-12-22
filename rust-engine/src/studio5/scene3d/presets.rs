//! Ready materials, with procedural textures that repeat without a visible border.

use rayon::prelude::*;

use super::material::{MapSlot, Material, Projection};
use super::math::{Vec3, mix, smoothstep, vec2, vec3};
use super::texture::{Channel, MapRef, Texture, color_from_srgb8};

pub const NAMES: &[&str] = &[
    "gold",
    "silver",
    "copper",
    "chrome",
    "brushedSteel",
    "aluminium",
    "castIron",
    "glossyPlastic",
    "mattePlastic",
    "rubber",
    "carPaint",
    "porcelain",
    "clearGlass",
    "greenGlass",
    "frostedGlass",
    "oak",
    "walnut",
    "marble",
    "granite",
    "concrete",
    "terracotta",
    "cotton",
    "velvet",
    "leather",
    "carbonFiber",
    "paper",
];

const SIZE: u32 = 512;

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    ((h ^ (h >> 15)) >> 8) as f32 / 16_777_216.0
}

/// Smooth noise from 0 to 1 that repeats after `nx` and `ny` cells. `u` and `v` go from 0 to 1.
fn noise(u: f32, v: f32, nx: i32, ny: i32, seed: u32) -> f32 {
    let (x, y) = (u * nx as f32, v * ny as f32);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (smoothstep(0.0, 1.0, x - x0), smoothstep(0.0, 1.0, y - y0));
    let at = |dx: i32, dy: i32| hash((x0 as i32 + dx).rem_euclid(nx), (y0 as i32 + dy).rem_euclid(ny), seed);
    mix(mix(at(0, 0), at(1, 0), fx), mix(at(0, 1), at(1, 1), fx), fy)
}

/// The sum of several octaves of noise, from 0 to 1.
fn fbm(u: f32, v: f32, nx: i32, ny: i32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut all, mut k) = (0.0, 0.0, 1.0);
    for o in 0..octaves {
        sum += k * noise(u, v, nx << o, ny << o, seed + o);
        all += k;
        k *= 0.5;
    }
    sum / all
}

/// Distances to the nearest and the second nearest point of a random pattern, and a random
/// number of the nearest cell.
fn cells(u: f32, v: f32, n: i32, seed: u32) -> (f32, f32, f32) {
    let (x, y) = (u * n as f32, v * n as f32);
    let (cx, cy) = (x.floor() as i32, y.floor() as i32);
    let (mut a, mut b, mut id) = (9.0f32, 9.0f32, 0.0);
    for j in -1..=1 {
        for i in -1..=1 {
            let (gx, gy) = ((cx + i).rem_euclid(n), (cy + j).rem_euclid(n));
            let px = (cx + i) as f32 + hash(gx, gy, seed);
            let py = (cy + j) as f32 + hash(gx, gy, seed + 1);
            let d = ((px - x) * (px - x) + (py - y) * (py - y)).sqrt();
            if d < a {
                (b, a) = (a, d);
                id = hash(gx, gy, seed + 2);
            } else if d < b {
                b = d;
            }
        }
    }
    (a, b, id)
}

/// The height of a plain weave with `n` threads, and 1 for the threads along U.
fn weave(u: f32, v: f32, n: i32) -> (f32, f32) {
    let (x, y) = (u * n as f32, v * n as f32);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let over = (x.floor() as i32 + y.floor() as i32) % 2 == 0;
    let bump = |t: f32| (t * std::f32::consts::PI).sin().max(0.0);
    if over { (bump(fy).sqrt() * (0.6 + 0.4 * bump(fx)), 1.0) } else { (bump(fx).sqrt() * (0.6 + 0.4 * bump(fy)), 0.0) }
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}

struct Maker {
    m: Material,
    images: Vec<(MapSlot, Texture)>,
    repeat: f32,
}

impl Maker {
    /// Adds an image. The function gives sRGB values from 0 to 1.
    fn map(&mut self, slot: MapSlot, f: impl Fn(f32, f32) -> [f32; 3] + Sync) -> Result<(), String> {
        let mut data = vec![255u8; (SIZE * SIZE * 4) as usize];
        data.par_chunks_exact_mut((SIZE * 4) as usize).enumerate().for_each(|(y, row)| {
            for (x, p) in row.chunks_exact_mut(4).enumerate() {
                let c = f((x as f32 + 0.5) / SIZE as f32, (y as f32 + 0.5) / SIZE as f32);
                for k in 0..3 {
                    p[k] = (c[k].clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        });
        let t = Texture::new(format!("{} {}", self.m.name, slot.name()), SIZE, SIZE, data)?;
        let r = MapRef { scale: vec2(self.repeat, self.repeat), ..MapRef::default() }.with_channel(Channel::R);
        self.m.maps.set(slot, Some(r));
        self.images.push((slot, t));
        Ok(())
    }

    fn gray(&mut self, slot: MapSlot, f: impl Fn(f32, f32) -> f32 + Sync) -> Result<(), String> {
        self.map(slot, |u, v| [f(u, v); 3])
    }
}

/// The material with the number `k` in [`NAMES`], and its images. `size` is the size of the
/// object. An object without UV coordinates gets a box projection.
pub fn material(k: usize, has_uv: bool, size: f32) -> Result<(Material, Vec<(MapSlot, Texture)>), String> {
    let name = *NAMES.get(k).ok_or("Unknown material preset")?;
    let metal = |c: [u8; 3], roughness: f32| Material { base_color: color_from_srgb8(c), metallic: 1.0, roughness, ..Material::named(name) };
    let solid = |c: [u8; 3], roughness: f32| Material { base_color: color_from_srgb8(c), roughness, ..Material::named(name) };
    let glass = |roughness: f32| Material { base_color: Vec3::ONE, transmission: 1.0, roughness, ior: 1.5, ..Material::named(name) };
    let mut o = Maker { m: solid([200, 200, 200], 0.5), images: Vec::new(), repeat: 2.0 };
    match name {
        "gold" => o.m = metal([255, 219, 145], 0.18),
        "silver" => o.m = metal([252, 250, 245], 0.15),
        "copper" => o.m = metal([250, 208, 192], 0.22),
        "chrome" => o.m = metal([196, 197, 197], 0.03),
        "aluminium" => o.m = metal([232, 233, 235], 0.35),
        "brushedSteel" => {
            o.m = Material { bump_scale: 0.05, ..metal([200, 202, 204], 1.0) };
            o.gray(MapSlot::Roughness, |u, v| 0.28 + 0.22 * fbm(u, v, 2, 256, 2, 11))?;
            o.gray(MapSlot::Bump, |u, v| fbm(u, v, 3, 256, 1, 12))?;
        }
        "castIron" => {
            o.m = Material { bump_scale: 0.6, ..metal([92, 92, 94], 1.0) };
            o.gray(MapSlot::Roughness, |u, v| 0.55 + 0.25 * fbm(u, v, 16, 16, 3, 21))?;
            o.gray(MapSlot::Bump, |u, v| fbm(u, v, 32, 32, 3, 22))?;
        }
        "glossyPlastic" => o.m = Material { clearcoat: 0.5, ..solid([204, 38, 38], 0.25) },
        "mattePlastic" => o.m = solid([60, 110, 170], 0.65),
        "rubber" => {
            o.m = Material { bump_scale: 0.15, specular: 0.6, ..solid([38, 38, 40], 0.85) };
            o.gray(MapSlot::Bump, |u, v| fbm(u, v, 64, 64, 2, 31))?;
        }
        "carPaint" => o.m = Material { metallic: 0.55, clearcoat: 1.0, clearcoat_roughness: 0.02, ..solid([150, 12, 20], 0.38) },
        "porcelain" => o.m = Material { clearcoat: 1.0, clearcoat_roughness: 0.03, ..solid([240, 238, 232], 0.35) },
        "clearGlass" => o.m = glass(0.0),
        "greenGlass" => o.m = Material { attenuation_color: color_from_srgb8([60, 130, 70]), attenuation_distance: size * 0.1, ..glass(0.02) },
        "frostedGlass" => o.m = glass(0.45),
        "oak" | "walnut" => {
            let (light, dark) = if name == "oak" { ([0.80, 0.62, 0.42], [0.58, 0.40, 0.24]) } else { ([0.45, 0.30, 0.20], [0.24, 0.15, 0.10]) };
            // Year rings: a wave with a distortion, much longer along U than along V.
            let grain = |u: f32, v: f32| {
                let ring = v * 10.0 + 1.6 * fbm(u, v, 1, 4, 3, 41);
                let wave = 0.5 + 0.5 * (ring * std::f32::consts::TAU).sin();
                (0.65 * wave.powf(1.5) + 0.35 * fbm(u, v, 4, 128, 2, 42)).clamp(0.0, 1.0)
            };
            o.m = Material { bump_scale: 0.2, ..solid([255, 255, 255], 1.0) };
            o.repeat = 1.0;
            o.map(MapSlot::BaseColor, move |u, v| blend(light, dark, grain(u, v)))?;
            o.gray(MapSlot::Roughness, move |u, v| 0.42 + 0.2 * grain(u, v))?;
            o.gray(MapSlot::Bump, move |u, v| 1.0 - grain(u, v))?;
        }
        "marble" => {
            o.m = Material { clearcoat: 0.6, clearcoat_roughness: 0.05, ..solid([255, 255, 255], 0.25) };
            o.repeat = 1.0;
            o.map(MapSlot::BaseColor, |u, v| {
                let n = fbm(u, v, 3, 3, 6, 51);
                let vein = 1.0 - ((u + v) * 2.0 * std::f32::consts::TAU + (n - 0.5) * 14.0).sin().abs();
                let fine = 1.0 - (fbm(u, v, 6, 6, 5, 58) * 2.0 - 1.0).abs();
                blend([0.94, 0.93, 0.92], [0.45, 0.46, 0.50], 0.75 * vein.powi(6) + 0.25 * fine.powi(12))
            })?;
        }
        "granite" => {
            o.m = Material { clearcoat: 0.4, clearcoat_roughness: 0.08, ..solid([255, 255, 255], 0.4) };
            o.map(MapSlot::BaseColor, |u, v| {
                let (a, _, id) = cells(u, v, 48, 61);
                let base = if id < 0.25 {
                    [0.18, 0.17, 0.18]
                } else if id < 0.6 {
                    [0.62, 0.56, 0.54]
                } else {
                    [0.78, 0.75, 0.73]
                };
                blend(base, [0.5, 0.48, 0.48], (a * 0.5 + 0.3 * fbm(u, v, 64, 64, 2, 64)).clamp(0.0, 0.6))
            })?;
        }
        "concrete" => {
            o.m = Material { bump_scale: 0.4, ..solid([255, 255, 255], 0.9) };
            let pores = |u: f32, v: f32| 1.0 - smoothstep(0.05, 0.16, cells(u, v, 24, 71).0);
            o.map(MapSlot::BaseColor, move |u, v| [0.62 + 0.14 * (fbm(u, v, 4, 4, 6, 72) - 0.5) - 0.15 * pores(u, v); 3])?;
            o.gray(MapSlot::Bump, move |u, v| 0.7 + 0.3 * fbm(u, v, 32, 32, 3, 73) - 0.6 * pores(u, v))?;
        }
        "terracotta" => {
            o.m = Material { bump_scale: 0.25, ..solid([255, 255, 255], 0.85) };
            o.map(MapSlot::BaseColor, |u, v| blend([0.78, 0.42, 0.28], [0.62, 0.31, 0.20], fbm(u, v, 5, 5, 5, 81)))?;
            o.gray(MapSlot::Bump, |u, v| fbm(u, v, 48, 48, 3, 82))?;
        }
        "cotton" => {
            o.m = Material { bump_scale: 0.6, sheen: 0.25, sheen_roughness: 0.6, specular: 0.4, ..solid([255, 255, 255], 0.95) };
            o.map(MapSlot::BaseColor, |u, v| {
                let h = weave(u, v, 64).0;
                blend([0.42, 0.50, 0.60], [0.80, 0.85, 0.90], h * (0.8 + 0.2 * fbm(u, v, 64, 64, 2, 91)))
            })?;
            o.gray(MapSlot::Bump, |u, v| weave(u, v, 64).0)?;
        }
        "velvet" => {
            o.m = Material {
                sheen: 1.0,
                sheen_color: color_from_srgb8([230, 90, 120]),
                sheen_roughness: 0.35,
                specular: 0.2,
                bump_scale: 0.1,
                ..solid([92, 10, 30], 0.95)
            };
            o.gray(MapSlot::Bump, |u, v| fbm(u, v, 128, 128, 1, 95))?;
        }
        "leather" => {
            o.m = Material { bump_scale: 0.7, ..solid([255, 255, 255], 1.0) };
            let grain = |u: f32, v: f32| {
                let (a, b, _) = cells(u, v, 40, 101);
                smoothstep(0.0, 0.35, b - a)
            };
            o.map(MapSlot::BaseColor, move |u, v| {
                blend([0.22, 0.11, 0.06], [0.46, 0.26, 0.15], grain(u, v) * (0.7 + 0.3 * fbm(u, v, 6, 6, 4, 103)))
            })?;
            o.gray(MapSlot::Roughness, move |u, v| 0.68 - 0.22 * grain(u, v))?;
            o.gray(MapSlot::Bump, move |u, v| grain(u, v))?;
        }
        "carbonFiber" => {
            o.m = Material { bump_scale: 0.15, metallic: 0.3, clearcoat: 1.0, clearcoat_roughness: 0.02, ..solid([255, 255, 255], 0.4) };
            o.map(MapSlot::BaseColor, |u, v| {
                let (h, along) = weave(u, v, 32);
                [0.06 + 0.14 * h * (0.5 + 0.5 * along); 3]
            })?;
            o.gray(MapSlot::Bump, |u, v| weave(u, v, 32).0)?;
        }
        _ => {
            o.m = Material { bump_scale: 0.12, specular: 0.5, ..solid([246, 243, 235], 0.9) };
            o.gray(MapSlot::Bump, |u, v| fbm(u, v, 48, 48, 4, 111))?;
        }
    }
    if !has_uv && !o.m.maps.is_empty() {
        o.m.projection = Projection::Box((size * 0.5).max(1e-4));
        o.m.maps.iter_mut().for_each(|(_, r)| r.scale = vec2(1.0, 1.0));
    }
    o.m.sanitize();
    Ok((o.m, o.images))
}

/// The material of a slot of a shape. Only the parts of the wine bottle have their own.
pub fn for_slot(slot: &str, m: &Material) -> Material {
    match slot {
        "Glass" => Material {
            base_color: Vec3::ONE,
            transmission: 1.0,
            roughness: 0.02,
            ior: 1.5,
            thin: true,
            specular_color: Vec3::ONE,
            attenuation_color: vec3(0.10, 0.22, 0.08),
            attenuation_distance: 0.02,
            ..Material::named("Glass")
        },
        "Wine" => Material { base_color: color_from_srgb8([58, 6, 18]), roughness: 0.05, ..Material::named("Wine") },
        "Capsule" => Material { base_color: color_from_srgb8([110, 14, 28]), metallic: 0.6, roughness: 0.35, ..Material::named("Capsule") },
        "Label" => Material { base_color: color_from_srgb8([244, 238, 222]), roughness: 0.85, ..Material::named("Label") },
        _ => m.clone(),
    }
}
