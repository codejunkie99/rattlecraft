//! Light from the surroundings: studio lights, a computed sky, gradients and panorama images.
//!
//! Each environment becomes a set of octahedral maps: one map for each step of the roughness,
//! and one map for diffuse light. The maps depend only on the kind of the environment. The
//! rotation and the intensity change the lookup, so they do not need a new computation.

use std::f32::consts::PI;
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::brdf::hammersley;
use super::math::{Vec2, Vec3, smoothstep, vec2, vec3};
use super::texture::{HdrImage, MapSource, floor};
use crate::studio5::once::once;

pub const STUDIOS: &[&str] = &["softbox", "strips", "white", "window", "warmCool"];

/// The source of the surrounding light.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum EnvKind {
    None,
    /// The same linear color from all directions.
    Color {
        color: Vec3,
    },
    Gradient {
        top: Vec3,
        horizon: Vec3,
        bottom: Vec3,
    },
    /// Lamps of a photo studio. `preset` is an index in [`STUDIOS`].
    Studio {
        preset: usize,
    },
    /// A clear sky. Angles are in degrees. `haze` goes from 0 to 1.
    Sky {
        elevation: f32,
        azimuth: f32,
        haze: f32,
        sun: f32,
        ground: Vec3,
    },
    /// An equirectangular panorama. `hdr` is the id of a panorama of the scene.
    Image {
        #[serde(default)]
        hdr: Option<u32>,
        #[serde(default)]
        source: Option<MapSource>,
    },
}

impl EnvKind {
    pub const NAMES: &'static [&'static str] = &["none", "color", "gradient", "studio", "sky", "image"];

    pub fn name(&self) -> &'static str {
        match self {
            EnvKind::None => "none",
            EnvKind::Color { .. } => "color",
            EnvKind::Gradient { .. } => "gradient",
            EnvKind::Studio { .. } => "studio",
            EnvKind::Sky { .. } => "sky",
            EnvKind::Image { .. } => "image",
        }
    }
}

/// What is visible where no object is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Backdrop {
    #[default]
    Transparent,
    /// Linear light.
    Color(Vec3),
    /// The environment, with a blur from 0 to 1.
    Environment(f32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Environment {
    pub source: EnvKind,
    pub intensity: f32,
    /// Rotation around the vertical axis in degrees.
    pub rotation: f32,
    pub backdrop: Backdrop,
}

impl Default for Environment {
    fn default() -> Self {
        Environment { source: EnvKind::Studio { preset: 0 }, intensity: 1.0, rotation: 0.0, backdrop: Backdrop::Transparent }
    }
}

/// An octahedral map: the directions of the sphere on a square. A border of one pixel repeats
/// the neighbors over the edge, so the filter needs no special case.
#[derive(Clone, Debug)]
pub struct OctMap {
    n: usize,
    data: Vec<[f32; 4]>,
}

/// The square position (0 to 1) of a direction.
#[inline(always)]
pub fn oct_encode(d: Vec3) -> Vec2 {
    let s = d.x.abs() + d.y.abs() + d.z.abs();
    let k = if s > 0.0 { 1.0 / s } else { 0.0 };
    let (x, y) = (d.x * k, d.z * k);
    let (x, y) = if d.y < 0.0 { ((1.0 - y.abs()) * 1f32.copysign(x), (1.0 - x.abs()) * 1f32.copysign(y)) } else { (x, y) };
    vec2(x * 0.5 + 0.5, y * 0.5 + 0.5)
}

pub fn oct_decode(uv: Vec2) -> Vec3 {
    let (x, y) = (uv.x * 2.0 - 1.0, uv.y * 2.0 - 1.0);
    let up = 1.0 - x.abs() - y.abs();
    let (x, z) = if up < 0.0 { ((1.0 - y.abs()) * 1f32.copysign(x), (1.0 - x.abs()) * 1f32.copysign(y)) } else { (x, y) };
    vec3(x, up, z).normalized()
}

/// The solid angle of a direction change, for each unit of area on the square from 0 to 1.
#[inline(always)]
pub fn oct_jacobian(d: Vec3) -> f32 {
    let s = d.x.abs() + d.y.abs() + d.z.abs();
    4.0 * s * s * s
}

impl OctMap {
    fn from_fn(n: usize, f: impl Fn(usize, usize) -> Vec3 + Sync) -> OctMap {
        let w = n + 2;
        let mut data = vec![[0.0f32; 4]; w * w];
        data.par_chunks_mut(w).enumerate().skip(1).take(n).for_each(|(y, row)| {
            for x in 0..n {
                let c = f(x, y - 1);
                row[x + 1] = [c.x, c.y, c.z, 0.0];
            }
        });
        for i in 0..n {
            let j = n - 1 - i;
            data[(i + 1) * w] = data[(j + 1) * w + 1];
            data[(i + 1) * w + n + 1] = data[(j + 1) * w + n];
        }
        for i in 0..n {
            let j = n - 1 - i;
            data[i + 1] = data[w + j + 1];
            data[(n + 1) * w + i + 1] = data[n * w + j + 1];
        }
        // All corners of the square are the same direction.
        data[0] = data[n * w + n];
        data[n + 1] = data[n * w + 1];
        data[(n + 1) * w] = data[w + n];
        data[(n + 1) * w + n + 1] = data[w + 1];
        OctMap { n, data }
    }

    /// The direction of a pixel center.
    fn dir(n: usize, x: usize, y: usize) -> Vec3 {
        oct_decode(vec2((x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32))
    }

    #[inline(always)]
    fn texel(&self, x: usize, y: usize) -> Vec3 {
        let p = &self.data[(y + 1) * (self.n + 2) + x + 1];
        vec3(p[0], p[1], p[2])
    }

    /// The value for a direction. The square has a fold at x = 0 and at z = 0 in the lower half of the sphere, and lines of
    /// the same height have a corner there. So a position near the fold gets its value from the two sides at its own height.
    #[inline]
    pub fn sample(&self, d: Vec3) -> Vec3 {
        if d.y < 0.0 {
            // Half of a pixel.
            let r = (d.x.abs() + d.y.abs() + d.z.abs()) / self.n as f32;
            if d.z.abs() < r {
                return self.read(vec3(d.x, d.y, -r)).lerp(self.read(vec3(d.x, d.y, r)), d.z / (2.0 * r) + 0.5);
            }
            if d.x.abs() < r {
                return self.read(vec3(-r, d.y, d.z)).lerp(self.read(vec3(r, d.y, d.z)), d.x / (2.0 * r) + 0.5);
            }
        }
        self.read(d)
    }

    #[inline]
    fn read(&self, d: Vec3) -> Vec3 {
        let uv = oct_encode(d);
        let n = self.n as f32;
        let (x, y) = (uv.x * n + 0.5, uv.y * n + 0.5);
        // The map has one more pixel on each side, so the last position is in the middle between two pixels. The comparison
        // also removes NaN.
        let x = if x > 0.0 { x.min(n + 0.5) } else { 0.0 };
        let y = if y > 0.0 { y.min(n + 0.5) } else { 0.0 };
        let (i, j) = (x as usize, y as usize);
        let (tx, ty) = (x - i as f32, y - j as f32);
        let w = self.n + 2;
        let k = j * w + i;
        let (r0, r1) = (&self.data[k..k + 2], &self.data[k + w..k + w + 2]);
        let mut out = [0.0f32; 4];
        let (a, b, c, d) = ((1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty);
        for c4 in 0..4 {
            out[c4] = r0[0][c4] * a + r0[1][c4] * b + r1[0][c4] * c + r1[1][c4] * d;
        }
        vec3(out[0], out[1], out[2])
    }

    fn half(&self) -> OctMap {
        OctMap::from_fn(self.n / 2, |x, y| {
            (self.texel(x * 2, y * 2) + self.texel(x * 2 + 1, y * 2) + self.texel(x * 2, y * 2 + 1) + self.texel(x * 2 + 1, y * 2 + 1)) * 0.25
        })
    }
}

/// Chooses directions with a probability that follows the brightness.
#[derive(Debug)]
pub struct EnvSampler {
    n: usize,
    /// Sums over the rows, and the sums in each row. Both start with 0 and end with 1.
    rows: Vec<f32>,
    cols: Vec<f32>,
    p: Vec<f32>,
}

impl EnvSampler {
    fn new(map: &OctMap) -> EnvSampler {
        let n = map.n;
        let mut p: Vec<f32> = (0..n * n)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % n, i / n);
                map.texel(x, y).average() * oct_jacobian(OctMap::dir(n, x, y))
            })
            .collect();
        let sum: f64 = p.iter().map(|v| *v as f64).sum();
        let mean = (sum / (n * n) as f64) as f32;
        // A small even part keeps the density above zero, for the filter between the pixels.
        p.iter_mut().for_each(|v| *v = if mean > 0.0 { *v / mean * 0.95 + 0.05 } else { 1.0 });
        let mut rows = vec![0.0f32; n + 1];
        let mut cols = vec![0.0f32; (n + 1) * n];
        let mut total = 0.0f64;
        for y in 0..n {
            let mut s = 0.0f64;
            for x in 0..n {
                s += p[y * n + x] as f64;
                cols[y * (n + 1) + x + 1] = s as f32;
            }
            let row = &mut cols[y * (n + 1)..(y + 1) * (n + 1)];
            row.iter_mut().for_each(|v| *v = (*v as f64 / s) as f32);
            total += s;
            rows[y + 1] = total as f32;
        }
        rows.iter_mut().for_each(|v| *v = (*v as f64 / total) as f32);
        let k = (n * n) as f64 / total;
        p.iter_mut().for_each(|v| *v = (*v as f64 * k) as f32);
        EnvSampler { n, rows, cols, p }
    }

    /// Returns a direction and its density per solid angle.
    pub fn sample(&self, u1: f32, u2: f32) -> (Vec3, f32) {
        let find = |c: &[f32], u: f32| {
            let i = c.partition_point(|v| *v <= u).clamp(1, self.n) - 1;
            let d = c[i + 1] - c[i];
            (i, if d > 0.0 { ((u - c[i]) / d).clamp(0.0, 0.999_99) } else { 0.5 })
        };
        let (y, fy) = find(&self.rows, u1);
        let (x, fx) = find(&self.cols[y * (self.n + 1)..(y + 1) * (self.n + 1)], u2);
        let d = oct_decode(vec2((x as f32 + fx) / self.n as f32, (y as f32 + fy) / self.n as f32));
        (d, self.p[y * self.n + x] / oct_jacobian(d))
    }

    pub fn pdf(&self, d: Vec3) -> f32 {
        let uv = oct_encode(d);
        let i = |v: f32| ((v * self.n as f32) as usize).min(self.n - 1);
        self.p[i(uv.y) * self.n + i(uv.x)] / oct_jacobian(d)
    }
}

/// The sun of a computed sky. The scene uses it as a directional light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sun {
    /// Direction to the sun.
    pub dir: Vec3,
    /// Irradiance on a surface that faces the sun.
    pub color: Vec3,
}

/// The computed maps of one environment.
#[derive(Debug)]
pub struct EnvMap {
    /// Reflected light for roughness 0 to 1 in even steps.
    levels: Vec<OctMap>,
    diffuse: OctMap,
    /// The panorama with its full size, for the background.
    image: Option<HdrImage>,
    sampler: OnceLock<EnvSampler>,
    pub sun: Option<Sun>,
    pub black: bool,
}

const LEVELS: usize = 8;

impl EnvMap {
    /// Computes the maps from the radiance of each direction. `n` is a power of two.
    pub fn build(n: usize, radiance: impl Fn(Vec3) -> Vec3 + Sync) -> EnvMap {
        let base = OctMap::from_fn(n, |x, y| {
            // Four samples for each pixel, because lamps have sharp edges.
            let mut s = Vec3::ZERO;
            for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                s += radiance(oct_decode(vec2((x as f32 + dx) / n as f32, (y as f32 + dy) / n as f32)));
            }
            s * 0.25
        });
        Self::from_base(base)
    }

    fn from_base(base: OctMap) -> EnvMap {
        let n = base.n;
        let black = base.data.iter().all(|p| p[0] <= 0.0 && p[1] <= 0.0 && p[2] <= 0.0);
        let mut mips = vec![base];
        while let Some(m) = mips.last().filter(|m| m.n > 2) {
            let h = m.half();
            mips.push(h);
        }
        // Diffuse light: the sum over all directions of a small level.
        let small = mips.iter().find(|m| m.n <= 32).unwrap_or(&mips[0]);
        let dirs: Vec<(Vec3, f32, Vec3)> = (0..small.n * small.n)
            .map(|i| {
                let d = OctMap::dir(small.n, i % small.n, i / small.n);
                (d, oct_jacobian(d), small.texel(i % small.n, i / small.n))
            })
            .collect();
        let dn = if n <= 8 { 8 } else { 64 };
        let diffuse = OctMap::from_fn(dn, |x, y| {
            let d = OctMap::dir(dn, x, y);
            let (mut s, mut w) = (Vec3::ZERO, 0.0);
            for (l, area, c) in &dirs {
                let k = d.dot(*l) * area;
                if k > 0.0 {
                    s += *c * k;
                    w += k;
                }
            }
            s / w
        });
        let mut levels = vec![mips[0].clone()];
        for i in 1..LEVELS {
            let rough = i as f32 / (LEVELS - 1) as f32;
            let size = match i {
                1..=3 => (n / 2).clamp(8.min(n), 128),
                _ => (n / 4).clamp(8.min(n), 64),
            };
            levels.push(prefilter(&mips, size, rough));
        }
        EnvMap { levels, diffuse, image: None, sampler: OnceLock::new(), sun: None, black }
    }

    /// Light from the direction `d` for a reflection with a roughness.
    #[inline]
    pub fn specular(&self, d: Vec3, roughness: f32) -> Vec3 {
        let x = roughness.clamp(0.0, 1.0) * (LEVELS - 1) as f32;
        let i = (x as usize).min(LEVELS - 1);
        let t = x - i as f32;
        let a = self.levels[i].sample(d);
        if t < 0.01 || i + 1 >= LEVELS { a } else { a.lerp(self.levels[i + 1].sample(d), t) }
    }

    /// The mean light on a surface with the normal `n`: irradiance divided by pi.
    #[inline]
    pub fn diffuse(&self, n: Vec3) -> Vec3 {
        self.diffuse.sample(n)
    }

    #[inline]
    pub fn radiance(&self, d: Vec3) -> Vec3 {
        self.levels[0].sample(d)
    }

    /// The radiance with the full size of the panorama.
    pub fn background(&self, d: Vec3, blur: f32) -> Vec3 {
        if blur > 0.0 {
            return self.specular(d, blur);
        }
        match &self.image {
            Some(i) => sample_panorama(i, d),
            None => self.radiance(d),
        }
    }

    pub fn sampler(&self) -> &EnvSampler {
        once(&self.sampler, || EnvSampler::new(&self.levels[0]))
    }
}

/// Two unit vectors at right angles to `d` that change smoothly, except at the direction straight down (Frisvad 2012).
/// The formula with two cases in `math` would turn the samples suddenly, and a line would be visible on smooth objects.
fn around(d: Vec3) -> (Vec3, Vec3) {
    if d.y < -0.999_9 {
        return (Vec3::X, Vec3::Z);
    }
    let a = 1.0 / (1.0 + d.y);
    let b = -d.x * d.z * a;
    (vec3(1.0 - d.x * d.x * a, -d.x, b), vec3(b, -d.z, 1.0 - d.z * d.z * a))
}

/// Averages the light around each direction with the GGX distribution. Each sample reads the
/// mip level that has the size of the sample (Krivanek and Colbert 2008).
fn prefilter(mips: &[OctMap], n: usize, rough: f32) -> OctMap {
    let alpha = (rough * rough).max(1e-3);
    let count = if rough < 0.5 { 48 } else { 96 };
    let base = mips[0].n as f32;
    let samples: Vec<(Vec3, f32)> = (0..count)
        .filter_map(|i| {
            let (u1, u2) = hammersley(i, count);
            let cos2 = (1.0 - u2) / (1.0 + (alpha * alpha - 1.0) * u2);
            let (c, s) = (cos2.sqrt(), (1.0 - cos2).max(0.0).sqrt());
            let (sp, cp) = (2.0 * PI * u1).sin_cos();
            let h = vec3(s * cp, s * sp, c);
            let l = vec3(2.0 * h.z * h.x, 2.0 * h.z * h.y, 2.0 * h.z * h.z - 1.0);
            // The density of `l` is D(h) / 4 when the view direction is the normal.
            let pdf = super::brdf::d_ggx(c, s * s, alpha) / 4.0;
            let area = 1.0 / (count as f32 * pdf);
            let pixel = 4.0 * PI / (base * base);
            (l.z > 0.0).then(|| (l, 0.5 * (area / pixel).max(1.0).log2() + 0.7))
        })
        .collect();
    OctMap::from_fn(n, |x, y| {
        let d = OctMap::dir(n, x, y);
        let (t, b) = around(d);
        let (mut sum, mut w) = (Vec3::ZERO, 0.0);
        for (l, lod) in &samples {
            let dir = t * l.x + b * l.y + d * l.z;
            let k = (*lod as usize).min(mips.len() - 1);
            let f = *lod - k as f32;
            let a = mips[k].sample(dir);
            let c = if k + 1 < mips.len() { a.lerp(mips[k + 1].sample(dir), f) } else { a };
            sum += c * l.z;
            w += l.z;
        }
        sum / w
    })
}

/// The direction of a panorama position: the center of the image looks along -Z.
fn panorama_uv(d: Vec3) -> Vec2 {
    vec2(d.x.atan2(-d.z) / (2.0 * PI) + 0.5, d.y.clamp(-1.0, 1.0).acos() / PI)
}

fn sample_panorama(i: &HdrImage, d: Vec3) -> Vec3 {
    let uv = panorama_uv(d);
    let (w, h) = (i.w as i32, i.h as i32);
    let (x, y) = (uv.x * w as f32 - 0.5, uv.y * h as f32 - 0.5);
    let (fx, fy) = (floor(x), floor(y));
    let p = |x: i32, y: i32| {
        let c = i.data[y.clamp(0, h - 1) as usize * w as usize + x.rem_euclid(w) as usize];
        vec3(c[0], c[1], c[2])
    };
    let (x0, y0) = (fx as i32, fy as i32);
    p(x0, y0).lerp(p(x0 + 1, y0), x - fx).lerp(p(x0, y0 + 1).lerp(p(x0 + 1, y0 + 1), x - fx), y - fy)
}

/// A lamp with a rectangular surface, far away.
struct Lamp {
    dir: Vec3,
    /// Tangents of half of the angles.
    w: f32,
    h: f32,
    edge: f32,
    color: Vec3,
}

impl Lamp {
    fn at(&self, d: Vec3) -> Vec3 {
        let c = d.dot(self.dir);
        if c <= 0.0 {
            return Vec3::ZERO;
        }
        let right = Vec3::Y.cross(self.dir).normalized_or(Vec3::X);
        let up = self.dir.cross(right);
        let (x, y) = ((d.dot(right) / c).abs(), (d.dot(up) / c).abs());
        let k = (1.0 - smoothstep(self.w * (1.0 - self.edge), self.w, x)) * (1.0 - smoothstep(self.h * (1.0 - self.edge), self.h, y));
        self.color * k
    }
}

fn direction(azimuth: f32, elevation: f32) -> Vec3 {
    let (sa, ca) = azimuth.to_radians().sin_cos();
    let (se, ce) = elevation.to_radians().sin_cos();
    vec3(sa * ce, se, ca * ce)
}

fn studio(preset: usize) -> EnvMap {
    let lamp = |az, el, w, h, edge, color: [f32; 3]| Lamp { dir: direction(az, el), w, h, edge, color: color.into() };
    let g = |v: f32| [v, v, v];
    // Floor, horizon and ceiling, then the lamps. Azimuth 0 is the side of the camera.
    let (low, mid, top, lamps) = match preset {
        1 => (
            g(0.02),
            g(0.05),
            g(0.04),
            vec![
                lamp(-75.0, 15.0, 0.16, 1.3, 0.1, g(14.0)),
                lamp(75.0, 15.0, 0.16, 1.3, 0.1, g(14.0)),
                lamp(0.0, 88.0, 1.1, 0.14, 0.1, g(9.0)),
                lamp(150.0, 25.0, 0.1, 1.0, 0.1, g(7.0)),
            ],
        ),
        2 => (g(0.75), g(1.0), g(1.15), vec![lamp(-50.0, 45.0, 0.9, 0.7, 0.6, g(1.4)), lamp(60.0, 30.0, 0.6, 0.6, 0.6, g(0.6))]),
        3 => (
            [0.1, 0.085, 0.07],
            [0.13, 0.115, 0.1],
            [0.16, 0.15, 0.14],
            // A window with two times two panes.
            [(-68.0, 32.0), (-46.0, 32.0), (-68.0, 5.0), (-46.0, 5.0)]
                .map(|(a, e)| lamp(a, e, 0.165, 0.21, 0.05, [9.0, 10.5, 12.5]))
                .into_iter()
                .collect(),
        ),
        4 => (
            [0.05, 0.04, 0.06],
            [0.1, 0.09, 0.12],
            [0.09, 0.09, 0.13],
            vec![
                lamp(-60.0, 30.0, 0.55, 0.7, 0.3, [9.0, 4.3, 1.7]),
                lamp(65.0, 25.0, 0.55, 0.8, 0.3, [1.3, 3.2, 8.5]),
                lamp(180.0, 50.0, 0.7, 0.25, 0.3, [3.0, 3.0, 3.2]),
            ],
        ),
        _ => (
            g(0.12),
            g(0.3),
            g(0.36),
            vec![
                lamp(-48.0, 38.0, 0.55, 0.55, 0.12, [6.6, 6.3, 5.9]),
                lamp(62.0, 18.0, 0.34, 0.75, 0.15, [1.7, 1.8, 2.0]),
                lamp(0.0, 86.0, 0.75, 0.5, 0.2, g(2.6)),
                lamp(165.0, 35.0, 0.5, 0.25, 0.2, g(3.0)),
            ],
        ),
    };
    let (low, mid, top): (Vec3, Vec3, Vec3) = (low.into(), mid.into(), top.into());
    EnvMap::build(512, move |d| {
        let base = if d.y < 0.0 { mid.lerp(low, smoothstep(0.0, 0.6, -d.y)) } else { mid.lerp(top, smoothstep(0.0, 0.8, d.y)) };
        lamps.iter().fold(base, |s, l| s + l.at(d))
    })
}

// ---- Sky ----------------------------------------------------------------------------------

const GROUND_R: f64 = 6360.0;
const TOP_R: f64 = 6460.0;

type D3 = [f64; 3];

/// Scattering and extinction at a height in kilometers: Rayleigh, haze and ozone, with the
/// coefficients of Bruneton (2017) for the wavelengths 680, 550 and 440 nanometers.
struct Air {
    rayleigh: D3,
    mie: f64,
    extinction: D3,
}

fn air(height: f64, haze: f64) -> Air {
    let h = height.max(0.0);
    let r = (-h / 8.0).exp();
    let m = (-h / 1.2).exp() * haze;
    let o = (1.0 - ((h - 25.0) / 15.0).abs()).max(0.0);
    let rayleigh = [5.802e-3, 13.558e-3, 33.1e-3].map(|v| v * r);
    let ozone = [0.650e-3, 1.881e-3, 0.085e-3];
    Air { rayleigh, mie: 3.996e-3 * m, extinction: std::array::from_fn(|i| rayleigh[i] + 4.44e-3 * m + ozone[i] * o) }
}

/// Distance along a ray to the top of the air, or to the ground.
fn path_end(r: f64, mu: f64) -> (f64, bool) {
    let b = r * mu;
    let ground = b * b - r * r + GROUND_R * GROUND_R;
    if mu < 0.0 && ground >= 0.0 {
        return ((-b - ground.sqrt()).max(0.0), true);
    }
    (-b + (b * b - r * r + TOP_R * TOP_R).max(0.0).sqrt(), false)
}

struct Sky {
    haze: f64,
    /// Transparency from a height (64 rows) along a direction (128 columns) to space.
    clear: Vec<D3>,
    /// Light after two or more scatterings, for the sun height.
    multi: Vec<D3>,
    albedo: D3,
}

const CW: usize = 128;
const CH: usize = 64;
const MW: usize = 24;
const MH: usize = 16;

impl Sky {
    fn new(haze: f64, albedo: D3) -> Sky {
        let mut s = Sky { haze, clear: Vec::new(), multi: Vec::new(), albedo };
        s.clear = (0..CW * CH)
            .into_par_iter()
            .map(|i| {
                let (mu, h) = ((i % CW) as f64 / (CW - 1) as f64, (i / CW) as f64 / (CH - 1) as f64);
                let r = GROUND_R + h * h * (TOP_R - GROUND_R);
                // More columns near the horizon of this height.
                let low = -(1.0 - (GROUND_R / r).powi(2)).max(0.0).sqrt();
                let mu = low + mu * mu * (1.0 - low);
                let (len, _) = path_end(r, mu.max(low + 1e-6));
                let n = 40;
                let mut sum = [0.0; 3];
                for k in 0..n {
                    let t = (k as f64 + 0.5) / n as f64 * len;
                    let q = (r * r + t * t + 2.0 * r * mu * t).sqrt();
                    let e = air(q - GROUND_R, haze).extinction;
                    (0..3).for_each(|c| sum[c] += e[c] * len / n as f64);
                }
                sum.map(|v| (-v).exp())
            })
            .collect();
        s.multi = (0..MW * MH).into_par_iter().map(|i| s.scatter_many(i % MW, i / MW)).collect();
        s
    }

    fn transparency(&self, r: f64, mu: f64) -> D3 {
        let low = -(1.0 - (GROUND_R / r).powi(2)).max(0.0).sqrt();
        if mu < low {
            return [0.0; 3];
        }
        let x = ((mu - low) / (1.0 - low)).clamp(0.0, 1.0).sqrt() * (CW - 1) as f64;
        let y = ((r - GROUND_R) / (TOP_R - GROUND_R)).clamp(0.0, 1.0).sqrt() * (CH - 1) as f64;
        grid(&self.clear, CW, CH, x, y)
    }

    /// The sum of all higher orders of scattering, with the method of Hillaire (2020).
    fn scatter_many(&self, x: usize, y: usize) -> D3 {
        let mu_s = -0.3 + 1.3 * x as f64 / (MW - 1) as f64;
        let r = GROUND_R + 0.01 + (y as f64 / (MH - 1) as f64) * (TOP_R - GROUND_R - 0.02);
        let sun = [(1.0 - mu_s * mu_s).max(0.0).sqrt(), mu_s, 0.0];
        let (mut l2, mut f) = ([0.0; 3], [0.0; 3]);
        let n = 64;
        for i in 0..n {
            let (u, v) = hammersley(i, n);
            let mu = 1.0 - 2.0 * u as f64;
            let s = (1.0 - mu * mu).max(0.0).sqrt();
            let phi = 2.0 * std::f64::consts::PI * v as f64;
            let d = [s * phi.cos(), mu, s * phi.sin()];
            let (a, b) = self.march(r, d, sun, 20, None);
            (0..3).for_each(|c| {
                l2[c] += a[c] / n as f64;
                f[c] += b[c] / n as f64;
            });
        }
        std::array::from_fn(|c| l2[c] / (1.0 - f[c].min(0.95)))
    }

    /// Light along a ray. The second result is the part that scatters in all directions. With a
    /// phase angle, the result has the directions of the scattering and the higher orders.
    fn march(&self, r: f64, d: D3, sun: D3, steps: usize, phase: Option<(f64, f64)>) -> (D3, D3) {
        let (len, ground) = path_end(r, d[1]);
        let (mut l, mut f, mut t) = ([0.0; 3], [0.0; 3], [1.0; 3]);
        let mut last = 0.0;
        for k in 0..steps {
            // Shorter steps near the start.
            let end = ((k + 1) as f64 / steps as f64).powi(2) * len;
            let (mid, dt) = ((last + end) * 0.5, end - last);
            last = end;
            let p = [d[0] * mid, r + d[1] * mid, d[2] * mid];
            let q = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            let mu_s = (p[0] * sun[0] + p[1] * sun[1] + p[2] * sun[2]) / q;
            let a = air(q - GROUND_R, self.haze);
            let s = self.transparency(q, mu_s);
            let multi = if phase.is_some() { self.multi_at(q, mu_s) } else { [0.0; 3] };
            for c in 0..3 {
                let scatter = a.rayleigh[c] + a.mie;
                let e = a.extinction[c].max(1e-9);
                let step = (-e * dt).exp();
                let whole = (1.0 - step) / e * t[c];
                let (pr, pm) = phase.unwrap_or((ISO, ISO));
                l[c] += whole * (s[c] * (a.rayleigh[c] * pr + a.mie * pm) + multi[c] * scatter);
                f[c] += whole * scatter;
                t[c] *= step;
            }
        }
        if ground {
            let mu_s = (d[0] * len * sun[0] + (r + d[1] * len) * sun[1] + d[2] * len * sun[2]) / GROUND_R;
            let s = self.transparency(GROUND_R, mu_s);
            for c in 0..3 {
                l[c] += t[c] * s[c] * mu_s.max(0.0) * self.albedo[c] / std::f64::consts::PI;
            }
        }
        (l, f)
    }

    fn multi_at(&self, r: f64, mu_s: f64) -> D3 {
        let x = ((mu_s + 0.3) / 1.3).clamp(0.0, 1.0) * (MW - 1) as f64;
        let y = ((r - GROUND_R) / (TOP_R - GROUND_R)).clamp(0.0, 1.0) * (MH - 1) as f64;
        grid(&self.multi, MW, MH, x, y)
    }
}

const ISO: f64 = 1.0 / (4.0 * std::f64::consts::PI);

fn grid(data: &[D3], w: usize, h: usize, x: f64, y: f64) -> D3 {
    let (i, j) = ((x as usize).min(w - 2), (y as usize).min(h - 2));
    let (tx, ty) = (x - i as f64, y - j as f64);
    let k = j * w + i;
    std::array::from_fn(|c| {
        let (a, b) = (data[k][c] + (data[k + 1][c] - data[k][c]) * tx, data[k + w][c] + (data[k + w + 1][c] - data[k + w][c]) * tx);
        a + (b - a) * ty
    })
}

fn sky(elevation: f32, azimuth: f32, haze: f32, sun_strength: f32, ground: Vec3) -> EnvMap {
    let model = Sky::new(0.3 + 5.0 * haze.clamp(0.0, 1.0) as f64, [ground.x as f64, ground.y as f64, ground.z as f64]);
    let to_sun = direction(azimuth, elevation);
    let sun = [to_sun.x as f64, to_sun.y as f64, to_sun.z as f64];
    let r = GROUND_R + 0.2;
    let g = 0.8f64;
    let look = |d: Vec3| {
        let d = [d.x as f64, d.y as f64, d.z as f64];
        let c = (d[0] * sun[0] + d[1] * sun[1] + d[2] * sun[2]).clamp(-1.0, 1.0);
        let rayleigh = 3.0 / (16.0 * std::f64::consts::PI) * (1.0 + c * c);
        let mie = 3.0 / (8.0 * std::f64::consts::PI) * (1.0 - g * g) * (1.0 + c * c) / ((2.0 + g * g) * (1.0 + g * g - 2.0 * g * c).powf(1.5));
        let v = model.march(r, d, sun, 24, Some((rayleigh, mie))).0;
        vec3(v[0] as f32, v[1] as f32, v[2] as f32)
    };
    // The sky changes slowly, so a small map is enough. The horizon is the exception: a map
    // with one sample for each pixel would show steps, so the lookup mixes both sides.
    let n = 256;
    let base = OctMap::from_fn(n, |x, y| look(OctMap::dir(n, x, y)));
    let mut map = EnvMap::from_base(base);
    let direct = model.transparency(r, sun[1]);
    let direct = vec3(direct[0] as f32, direct[1] as f32, direct[2] as f32);
    // The eye and the camera adapt to dark light, but not completely.
    let total = (map.diffuse(Vec3::Y) * PI + direct * to_sun.y.max(0.0)).luminance();
    let scale = PI / (total.max(1e-4).powf(0.75) * 0.7f32.powf(0.25));
    for l in map.levels.iter_mut().chain(std::iter::once(&mut map.diffuse)) {
        l.data.par_iter_mut().for_each(|p| *p = p.map(|v| v * scale));
    }
    let color = direct * scale * sun_strength;
    map.sun = (color.max_component() > 1e-4).then_some(Sun { dir: to_sun, color });
    map
}

// ---- Cache --------------------------------------------------------------------------------

/// Finds the maps of an environment in the cache, or computes them. `image` gives the panorama
/// for [`EnvKind::Image`], with a key for its contents.
pub fn maps(kind: &EnvKind, image: Option<(u64, &dyn Fn() -> HdrImage)>) -> Arc<EnvMap> {
    static CACHE: Mutex<Vec<(String, Arc<EnvMap>)>> = Mutex::new(Vec::new());
    let key = format!("{}#{}", serde_json::to_string(kind).unwrap_or_default(), image.as_ref().map_or(0, |i| i.0));
    let lock = || CACHE.lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut c = lock();
        if let Some(i) = c.iter().position(|(k, _)| *k == key) {
            let e = c.remove(i);
            let map = e.1.clone();
            c.push(e);
            return map;
        }
    }
    let map = Arc::new(compute(kind, image.map(|i| i.1)));
    let mut c = lock();
    if c.len() >= 6 {
        c.remove(0);
    }
    c.push((key, map.clone()));
    map
}

fn compute(kind: &EnvKind, image: Option<&dyn Fn() -> HdrImage>) -> EnvMap {
    match kind {
        EnvKind::None => EnvMap::build(8, |_| Vec3::ZERO),
        EnvKind::Color { color } => EnvMap::build(8, |_| *color),
        EnvKind::Gradient { top, horizon, bottom } => EnvMap::build(128, |d| {
            // An even change over the angle, not over the height.
            let a = d.y.clamp(-1.0, 1.0).asin() / (PI * 0.5);
            if a < 0.0 { horizon.lerp(*bottom, -a) } else { horizon.lerp(*top, a) }
        }),
        EnvKind::Studio { preset } => studio(*preset),
        EnvKind::Sky { elevation, azimuth, haze, sun, ground } => sky(*elevation, *azimuth, *haze, *sun, *ground),
        EnvKind::Image { .. } => match image {
            None => EnvMap::build(8, |_| Vec3::ZERO),
            Some(load) => {
                let img = load();
                let n = (img.h.next_power_of_two() as usize).clamp(64, 1024);
                // The map reads the image with a filter of two times two pixels, so the image
                // must not have much more pixels than the map.
                let small = img.clone().reduced((n * 2) as u32);
                let mut m = EnvMap::build(n, |d| sample_panorama(&small, d));
                m.image = Some(img);
                m
            }
        },
    }
}

/// Rotates a direction of the scene into the environment.
#[derive(Clone, Copy, Debug)]
pub struct EnvRotation {
    s: f32,
    c: f32,
}

impl EnvRotation {
    pub fn new(degrees: f32) -> EnvRotation {
        let (s, c) = degrees.to_radians().sin_cos();
        EnvRotation { s, c }
    }

    #[inline(always)]
    pub fn to_env(&self, d: Vec3) -> Vec3 {
        vec3(d.x * self.c - d.z * self.s, d.y, d.x * self.s + d.z * self.c)
    }

    #[inline(always)]
    pub fn to_scene(&self, d: Vec3) -> Vec3 {
        vec3(d.x * self.c + d.z * self.s, d.y, -d.x * self.s + d.z * self.c)
    }
}

/// Light from below the real surface cannot arrive. A normal map can turn the reflection `r`
/// below the surface with the normal `n`, so the reflection becomes darker there.
#[inline(always)]
pub fn horizon_fade(r: Vec3, n: Vec3) -> f32 {
    let h = (1.0 + 1.3 * r.dot(n)).clamp(0.0, 1.0);
    h * h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_survive_the_octahedral_map() {
        let mut area = 0.0f64;
        for i in 0..4096u32 {
            let (u, v) = hammersley(i, 4096);
            let d = oct_decode(vec2(u, v));
            let uv = oct_encode(d);
            assert!((uv - vec2(u, v)).length() < 1e-5 && (d.length() - 1.0).abs() < 1e-5);
            area += oct_jacobian(d) as f64 / 4096.0;
        }
        assert!((area - 4.0 * std::f64::consts::PI).abs() < 0.02, "{area}");
    }

    #[test]
    fn the_map_has_no_seam() {
        let m = OctMap::from_fn(64, |x, y| OctMap::dir(64, x, y));
        for i in 0..5000u32 {
            let (u, v) = hammersley(i, 5000);
            // Many directions near the lower pole, where the four corners meet.
            let d = if i % 2 == 0 { oct_decode(vec2(u, v)) } else { vec3(u - 0.5, -3.0, v - 0.5).normalized() };
            assert!((m.sample(d) - d).length() < 0.03, "{d:?} {:?}", m.sample(d));
        }
        assert!(m.sample(vec3(f32::NAN, 0.0, 0.0)).is_finite());
    }

    #[test]
    fn a_reflection_changes_smoothly_with_the_direction() {
        for d in [vec3(0.6, 0.0, 0.8), vec3(-0.48, 0.6, -0.64), vec3(0.0, -0.8, 0.6), Vec3::Y, -Vec3::Y] {
            let (t, b) = around(d);
            for v in [t.length() - 1.0, b.length() - 1.0, t.dot(b), t.dot(d), b.dot(d)] {
                assert!(v.abs() < 1e-5, "{d:?}");
            }
        }
        let m = maps(&EnvKind::Studio { preset: 0 }, None);
        // The reflections of the lamps have sharp edges on smooth objects, so only rough ones can show a line of the map.
        for rough in [0.6f32, 0.8, 1.0] {
            for elevation in [-40.0f32, -10.0, 20.0, 50.0] {
                let (sin, cos) = elevation.to_radians().sin_cos();
                let at = |i: i32| {
                    let a = (i as f32 * 0.5).to_radians();
                    m.specular(vec3(a.cos() * cos, sin, a.sin() * cos), rough).average()
                };
                for i in 0..720 {
                    let bend = (at(i + 2) - 2.0 * at(i + 1) + at(i)).abs() / at(i + 1).max(1e-3);
                    assert!(bend < 0.03, "roughness {rough}, elevation {elevation}, azimuth {}: {bend}", i as f32 * 0.5);
                }
            }
        }
    }

    #[test]
    fn even_light_stays_even() {
        let m = EnvMap::build(64, |_| vec3(0.5, 1.0, 2.0));
        for i in 0..200 {
            let (u, v) = hammersley(i, 200);
            let d = oct_decode(vec2(u, v));
            assert!((m.diffuse(d) - vec3(0.5, 1.0, 2.0)).max_abs() < 1e-4);
            assert!((m.specular(d, v) - vec3(0.5, 1.0, 2.0)).max_abs() < 1e-4);
        }
    }

    #[test]
    fn diffuse_light_from_a_half_sphere_has_the_known_values() {
        // The sky above has the radiance 1. The light on a surface with the angle a to the top
        // is (1 + cos a) / 2.
        let m = EnvMap::build(256, |d| if d.y > 0.0 { Vec3::ONE } else { Vec3::ZERO });
        for deg in [0.0f32, 30.0, 60.0, 90.0, 120.0, 180.0] {
            let a = deg.to_radians();
            let got = m.diffuse(vec3(a.sin(), a.cos(), 0.0)).x;
            assert!((got - (1.0 + a.cos()) / 2.0).abs() < 0.02, "{deg}: {got}");
        }
        // A mirror sees a sharp edge, a rough surface a soft one.
        assert!(m.specular(vec3(1.0, 0.05, 0.0).normalized(), 0.0).x > 0.99);
        let soft = m.specular(vec3(1.0, 0.0, 0.0), 0.6).x;
        assert!((soft - 0.5).abs() < 0.05, "{soft}");
    }

    #[test]
    fn samples_follow_the_brightness_and_have_the_correct_density() {
        let lamp = vec3(0.3, 0.8, -0.5).normalized();
        let f = |d: Vec3| if d.dot(lamp) > 0.97 { Vec3::splat(50.0) } else { Vec3::splat(0.2) };
        let m = EnvMap::build(128, f);
        let s = m.sampler();
        let n = 20_000;
        let (mut sum, mut near) = (0.0f64, 0);
        for i in 0..n {
            let (u, v) = hammersley(i, n);
            let (d, pdf) = s.sample(u, v);
            assert!((s.pdf(d) - pdf).abs() < pdf * 0.02 + 1e-4, "{pdf} {}", s.pdf(d));
            sum += (m.radiance(d).x / pdf) as f64;
            near += (d.dot(lamp) > 0.96) as u32;
        }
        let exact = 2.0 * std::f64::consts::PI * (0.03 * 50.0 + 1.97 * 0.2);
        assert!((sum / n as f64 - exact).abs() < exact * 0.02, "{} {exact}", sum / n as f64);
        assert!(near > n / 2);
    }

    #[test]
    fn the_sky_is_blue_and_the_low_sun_is_red() {
        let noon = sky(60.0, 0.0, 0.1, 1.0, Vec3::splat(0.2));
        let up = noon.radiance(vec3(0.0, 1.0, -0.4).normalized());
        assert!(up.z > up.y && up.y > up.x && up.x > 0.0, "{up:?}");
        let s = noon.sun.unwrap();
        assert!(s.color.x > s.color.z && s.color.z > s.color.x * 0.5 && s.dir.y > 0.8, "{s:?}");
        let evening = sky(2.0, 0.0, 0.1, 1.0, Vec3::splat(0.2));
        let e = evening.sun.unwrap();
        assert!(e.color.x > e.color.z * 5.0, "{e:?}");
        // The light on the ground is near the light of the standard scene.
        let ground = (noon.diffuse(Vec3::Y) * PI + s.color * s.dir.y).luminance() / PI;
        assert!(ground > 0.8 && ground < 1.4, "{ground}");
        assert!(sky(-20.0, 0.0, 0.1, 1.0, Vec3::ZERO).sun.is_none());
    }

    #[test]
    fn a_panorama_has_its_center_in_front_of_the_camera() {
        // Four columns: back, left (-X), front (-Z), right (+X).
        let mut data = Vec::new();
        for y in 0..64 {
            for x in 0..128 {
                let c = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0]][((x + 16) / 32) % 4];
                data.push(if y < 32 { c } else { [0.0; 3] });
            }
        }
        let img = HdrImage { w: 128, h: 64, data: Arc::new(data) };
        let m = compute(&EnvKind::Image { hdr: None, source: None }, Some(&|| img.clone()));
        let at = |x: f32, z: f32| m.background(vec3(x, 0.4, z).normalized(), 0.0);
        assert_eq!(at(0.0, -1.0), vec3(0.0, 0.0, 1.0));
        assert_eq!(at(1.0, 0.0), vec3(1.0, 1.0, 0.0));
        assert_eq!(at(-1.0, 0.0), vec3(0.0, 1.0, 0.0));
        assert_eq!(at(0.0, 1.0), vec3(1.0, 0.0, 0.0));
        assert!((m.radiance(vec3(0.0, 0.4, -1.0).normalized()) - vec3(0.0, 0.0, 1.0)).max_abs() < 1e-3);
        assert_eq!(at(0.0, -0.001).y, 0.0);
    }

    #[test]
    fn the_cache_returns_the_same_maps() {
        let k = EnvKind::Color { color: vec3(0.123, 0.4, 0.7) };
        // Other tests use the cache at the same time, so one attempt can fail.
        assert!((0..20).any(|_| Arc::ptr_eq(&maps(&k, None), &maps(&k, None))));
        let r = EnvRotation::new(37.0);
        let d = vec3(0.3, 0.5, -0.8);
        assert!((r.to_scene(r.to_env(d)) - d).max_abs() < 1e-6);
    }
}
