//! The reflection model: GGX with the height-correlated Smith function and the Fresnel term of
//! Schlick, a clear coat, and sheen for fabric.
//!
//! A table keeps the reflected part of the light for each angle and roughness. It has two uses:
//! the light that single scattering loses comes back into the specular part (Turquin 2019), and
//! the diffuse part gets only the light that the specular part leaves. So a white surface under
//! white light from all directions stays white, and no surface reflects more than it gets.

use std::f32::consts::PI;
use std::sync::OnceLock;

use rayon::prelude::*;

use super::math::{Vec3, vec3};

/// Direct light on a perfect mirror would be a point. This limit keeps the highlight visible.
pub const MIN_ROUGHNESS: f32 = 0.045;

/// The distribution of the microfacet normals. `s2` is the squared sine between `n` and `h`,
/// which is more exact than `1 - nh * nh` for a smooth surface.
#[inline(always)]
pub fn d_ggx(nh: f32, s2: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = a2 * nh * nh + s2;
    a2 / (PI * d * d)
}

/// Smith shadowing and masking, divided by `4 nl nv`.
#[inline(always)]
pub fn v_smith(nl: f32, nv: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let a = nv * (a2 + (1.0 - a2) * nl * nl).sqrt();
    let b = nl * (a2 + (1.0 - a2) * nv * nv).sqrt();
    0.5 / (a + b).max(1e-7)
}

/// Smith masking for one direction.
#[inline(always)]
pub fn g1_smith(nv: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    2.0 * nv / (nv + (a2 + (1.0 - a2) * nv * nv).sqrt()).max(1e-7)
}

#[inline(always)]
pub fn schlick_weight(cos: f32) -> f32 {
    let k = (1.0 - cos).clamp(0.0, 1.0);
    let k2 = k * k;
    k2 * k2 * k
}

/// The exact Fresnel reflectance of a surface between two clear materials. `eta` is the ratio
/// of the index inside to the index outside. The result is 1 for total reflection.
pub fn fresnel_dielectric(cos_i: f32, eta: f32) -> f32 {
    let c = cos_i.clamp(0.0, 1.0);
    let g2 = eta * eta - 1.0 + c * c;
    if g2 <= 0.0 {
        return 1.0;
    }
    let g = g2.sqrt();
    let a = (g - c) / (g + c);
    let b = (c * (g + c) - 1.0) / (c * (g - c) + 1.0);
    (0.5 * a * a * (1.0 + b * b)).min(1.0)
}

/// Distribution for fabric (Estevez and Kulla 2017).
#[inline(always)]
pub fn d_charlie(nh: f32, alpha: f32) -> f32 {
    let inv = 1.0 / alpha.max(0.04);
    let s = (1.0 - nh * nh).max(1e-5).sqrt();
    (2.0 + inv) * s.powf(inv) / (2.0 * PI)
}

#[inline(always)]
pub fn v_fabric(nl: f32, nv: f32) -> f32 {
    1.0 / (4.0 * (nl + nv - nl * nv)).max(1e-5)
}

/// A microfacet normal that is visible from `v` (Dupuy and Benyoub 2023). Z is the normal.
#[inline]
pub fn sample_visible_normal(v: Vec3, alpha: f32, u1: f32, u2: f32) -> Vec3 {
    let vh = vec3(alpha * v.x, alpha * v.y, v.z).normalized();
    let (s, c) = (2.0 * PI * u1).sin_cos();
    let z = (1.0 - u2) * (1.0 + vh.z) - vh.z;
    let r = (1.0 - z * z).max(0.0).sqrt();
    let h = vec3(r * c + vh.x, r * s + vh.y, z + vh.z);
    vec3(alpha * h.x, alpha * h.y, h.z.max(1e-6)).normalized()
}

/// Points that cover the unit square evenly.
#[inline]
pub fn hammersley(i: u32, n: u32) -> (f32, f32) {
    ((i as f32 + 0.5) / n as f32, i.reverse_bits() as f32 * (1.0 / 4_294_967_296.0))
}

const N: usize = 48;

/// Reflected light for a normal reflectance of 0 and 1, and the reflected light of the sheen.
#[derive(Clone, Copy, Debug, Default)]
pub struct Albedo {
    pub a: f32,
    pub b: f32,
    pub sheen: f32,
}

pub struct Table(Vec<Albedo>);

impl Table {
    pub fn get() -> &'static Table {
        static T: OnceLock<Table> = OnceLock::new();
        T.get_or_init(Table::compute)
    }

    fn compute() -> Table {
        let samples = 512u32;
        let cells: Vec<Albedo> = (0..N * N)
            .into_par_iter()
            .map(|i| {
                // The square gives more cells to grazing angles, where the values change fast.
                let x = (i % N) as f32 / (N - 1) as f32;
                let nv = (x * x).max(1e-4);
                let rough = (i / N) as f32 / (N - 1) as f32;
                let alpha = (rough * rough).max(1e-4);
                let v = vec3((1.0 - nv * nv).max(0.0).sqrt(), 0.0, nv);
                let g1 = g1_smith(nv, alpha);
                let mut out = Albedo::default();
                for k in 0..samples {
                    let (u1, u2) = hammersley(k, samples);
                    let h = sample_visible_normal(v, alpha, u1, u2);
                    let vh = v.dot(h).max(0.0);
                    let l = h * (2.0 * vh) - v;
                    if l.z > 0.0 {
                        let w = 4.0 * l.z * nv * v_smith(l.z, nv, alpha) / g1;
                        let f = schlick_weight(vh);
                        out.a += w * (1.0 - f);
                        out.b += w * f;
                    }
                    // Even directions over the half sphere for the sheen.
                    let (s, c) = (2.0 * PI * u1).sin_cos();
                    let r = (1.0 - u2 * u2).max(0.0).sqrt();
                    let l = vec3(r * c, r * s, u2);
                    let h = (l + v).normalized();
                    out.sheen += d_charlie(h.z, alpha) * v_fabric(u2, nv) * u2 * 2.0 * PI;
                }
                let k = 1.0 / samples as f32;
                Albedo { a: out.a * k, b: out.b * k, sheen: (out.sheen * k).min(1.0) }
            })
            .collect();
        Table(cells)
    }

    #[inline]
    pub fn at(&self, nv: f32, roughness: f32) -> Albedo {
        let m = (N - 1) as f32;
        let x = nv.clamp(0.0, 1.0).sqrt() * m;
        let y = roughness.clamp(0.0, 1.0) * m;
        let (i, j) = ((x as usize).min(N - 2), (y as usize).min(N - 2));
        let (tx, ty) = (x - i as f32, y - j as f32);
        let k = j * N + i;
        let c = [&self.0[k], &self.0[k + 1], &self.0[k + N], &self.0[k + N + 1]];
        let w = [(1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty];
        let mut o = Albedo::default();
        for (c, w) in c.iter().zip(w) {
            o.a += c.a * w;
            o.b += c.b * w;
            o.sheen += c.sheen * w;
        }
        o
    }
}

/// The reflection of one surface point for one view direction. `Lobes::new` does the work that
/// does not depend on the light.
#[derive(Clone, Copy, Debug)]
pub struct Lobes {
    pub n: Vec3,
    pub v: Vec3,
    pub nv: f32,
    pub alpha: f32,
    pub roughness: f32,
    pub f0: Vec3,
    pub f90: f32,
    /// Factor for the light that a single reflection loses.
    pub gain: Vec3,
    /// The reflected part of the specular layer, with the gain.
    pub spec_albedo: Vec3,
    /// Diffuse color, after the part that the specular layer reflects.
    pub diffuse: Vec3,
    /// The part of the light that goes into the base for transmission.
    pub below: f32,
    pub coat: f32,
    pub coat_alpha: f32,
    pub coat_roughness: f32,
    pub coat_n: Vec3,
    pub coat_nv: f32,
    /// The part of the light that the clear coat reflects.
    pub coat_albedo: f32,
    pub sheen: Vec3,
    pub sheen_alpha: f32,
    pub sheen_albedo: f32,
    /// The part of the light that goes through the coat and the sheen to the base.
    pub base_weight: f32,
}

/// The inputs of [`Lobes::new`] after all maps.
#[derive(Clone, Copy, Debug)]
pub struct Reflection {
    pub n: Vec3,
    pub v: Vec3,
    pub base: Vec3,
    pub metallic: f32,
    pub roughness: f32,
    pub f0: Vec3,
    pub f90: f32,
    pub coat: f32,
    pub coat_roughness: f32,
    pub coat_n: Vec3,
    pub sheen: Vec3,
    pub sheen_roughness: f32,
}

impl Lobes {
    #[inline]
    pub fn new(r: &Reflection, table: &Table) -> Lobes {
        let nv = r.n.dot(r.v).max(1e-4);
        let e = table.at(nv, r.roughness);
        let single = e.a + e.b;
        let f0 = r.f0.lerp(r.base, r.metallic);
        let f90 = r.f90 + (1.0 - r.f90) * r.metallic;
        let gain = Vec3::ONE + f0 * ((1.0 - single) / single.max(0.1));
        let spec_albedo = (f0 * e.a + Vec3::splat(f90 * e.b)) * gain;
        let below = (1.0 - spec_albedo.max_component()).max(0.0) * (1.0 - r.metallic);
        let mut out = Lobes {
            n: r.n,
            v: r.v,
            nv,
            alpha: r.roughness * r.roughness,
            roughness: r.roughness,
            f0,
            f90,
            gain,
            spec_albedo,
            diffuse: r.base * below,
            below,
            coat: r.coat,
            coat_alpha: 0.0,
            coat_roughness: r.coat_roughness,
            coat_n: r.coat_n,
            coat_nv: 1.0,
            coat_albedo: 0.0,
            sheen: r.sheen,
            sheen_alpha: 0.0,
            sheen_albedo: 0.0,
            base_weight: 1.0,
        };
        if r.sheen != Vec3::ZERO {
            out.sheen_alpha = r.sheen_roughness * r.sheen_roughness;
            out.sheen_albedo = table.at(nv, r.sheen_roughness).sheen;
            out.base_weight *= 1.0 - r.sheen.max_component() * out.sheen_albedo;
        }
        if r.coat > 0.0 {
            out.coat_alpha = r.coat_roughness * r.coat_roughness;
            out.coat_nv = r.coat_n.dot(r.v).max(1e-4);
            let c = table.at(out.coat_nv, r.coat_roughness);
            out.coat_albedo = r.coat * (0.04 * c.a + c.b);
            out.base_weight *= 1.0 - out.coat_albedo;
        }
        out
    }

    /// The reflected radiance for light from direction `l` with the irradiance 1 on a surface
    /// that faces the light. `min_alpha` limits the size of highlights of small lights.
    #[inline]
    pub fn eval(&self, l: Vec3, min_alpha: f32) -> Vec3 {
        let nl = self.n.dot(l);
        if nl <= 0.0 && (self.coat == 0.0 || self.coat_n.dot(l) <= 0.0) {
            return Vec3::ZERO;
        }
        let half = (l + self.v).normalized();
        let vh = self.v.dot(half).max(0.0);
        let mut out = Vec3::ZERO;
        if nl > 0.0 {
            let nh = self.n.dot(half).max(0.0);
            let a = self.alpha.max(min_alpha);
            let d = d_ggx(nh, self.n.cross(half).length_squared(), a) * v_smith(nl, self.nv, a);
            let f = self.f0 + (Vec3::splat(self.f90) - self.f0) * schlick_weight(vh);
            out = (self.diffuse * (1.0 / PI) + f * self.gain * d) * nl;
            if self.sheen != Vec3::ZERO {
                out += self.sheen * (d_charlie(nh, self.sheen_alpha) * v_fabric(nl, self.nv) * nl) / self.base_weight.max(0.01);
            }
            out = out * self.base_weight;
        }
        if self.coat > 0.0 {
            let nl = self.coat_n.dot(l);
            if nl > 0.0 {
                let a = self.coat_alpha.max(min_alpha);
                let nh = self.coat_n.dot(half).max(0.0);
                let d = d_ggx(nh, self.coat_n.cross(half).length_squared(), a) * v_smith(nl, self.coat_nv, a);
                out += Vec3::splat(self.coat * (0.04 + 0.96 * schlick_weight(vh)) * d * nl);
            }
        }
        out
    }

    /// The probability density of [`Lobes::sample_specular`] for the direction `l`.
    #[inline]
    pub fn specular_pdf(&self, l: Vec3) -> f32 {
        ggx_pdf(self.n, self.v, l, self.alpha)
    }
}

/// Density per solid angle of a reflection at a visible microfacet normal.
#[inline]
pub fn ggx_pdf(n: Vec3, v: Vec3, l: Vec3, alpha: f32) -> f32 {
    let (nv, nl) = (n.dot(v), n.dot(l));
    if nv <= 0.0 || nl <= 0.0 {
        return 0.0;
    }
    let half = (l + v).normalized();
    let nh = n.dot(half).max(0.0);
    d_ggx(nh, n.cross(half).length_squared(), alpha) * g1_smith(nv, alpha) / (4.0 * nv)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reflection(base: f32, metallic: f32, roughness: f32, nv: f32) -> Reflection {
        Reflection {
            n: Vec3::Z,
            v: vec3((1.0f32 - nv * nv).sqrt(), 0.0, nv),
            base: Vec3::splat(base),
            metallic,
            roughness,
            f0: Vec3::splat(0.04),
            f90: 1.0,
            coat: 0.0,
            coat_roughness: 0.1,
            coat_n: Vec3::Z,
            sheen: Vec3::ZERO,
            sheen_roughness: 0.5,
        }
    }

    /// The reflected part of light with the radiance 1 from all directions. The samples follow the
    /// highlight, the cosine and the highlight of the coat (balance heuristic). The coat needs its
    /// own samples, because its highlight is so narrow that the others miss most of it.
    fn furnace(r: &Reflection) -> f32 {
        let lobes = Lobes::new(r, Table::get());
        let n = 6000;
        let ways = if r.coat > 0.0 { 3 } else { 2 };
        let mut sum = 0.0f64;
        for i in 0..n {
            let (u1, u2) = hammersley(i, n);
            for k in 0..ways {
                let l = if k == 1 {
                    let (s, c) = (2.0 * PI * u1).sin_cos();
                    vec3(u2.sqrt() * c, u2.sqrt() * s, (1.0 - u2).sqrt())
                } else {
                    let h = sample_visible_normal(r.v, if k == 0 { lobes.alpha } else { lobes.coat_alpha }, u1, u2);
                    h * (2.0 * r.v.dot(h)) - r.v
                };
                if l.z <= 0.0 {
                    continue;
                }
                let coat = if ways == 3 { ggx_pdf(r.n, r.v, l, lobes.coat_alpha) } else { 0.0 };
                let pdf = lobes.specular_pdf(l) + l.z / PI + coat;
                sum += (lobes.eval(l, 0.0).x / pdf) as f64;
            }
        }
        (sum / n as f64) as f32
    }

    #[test]
    fn a_white_surface_under_white_light_stays_white() {
        for rough in [0.1, 0.3, 0.5, 0.75, 1.0] {
            for nv in [0.1, 0.3, 0.6, 0.95] {
                for metallic in [0.0, 1.0] {
                    let e = furnace(&reflection(1.0, metallic, rough, nv));
                    assert!(e < 1.012 && e > 0.985, "roughness {rough} nv {nv} metallic {metallic}: {e}");
                }
                // A dark surface reflects only its highlight.
                let e = furnace(&reflection(0.0, 0.0, rough, nv));
                assert!(e > 0.0 && e < 0.75, "{e}");
            }
        }
    }

    #[test]
    fn a_coat_and_sheen_do_not_add_energy() {
        for nv in [0.05, 0.2, 0.5, 1.0] {
            let mut r = reflection(1.0, 0.0, 0.6, nv);
            r.coat = 1.0;
            let e = furnace(&r);
            assert!(e < 1.012 && e > 0.985, "coat {nv}: {e}");
            let mut r = reflection(1.0, 0.0, 0.8, nv);
            r.sheen = Vec3::ONE;
            let e = furnace(&r);
            assert!(e < 1.03 && e > 0.93, "sheen {nv}: {e}");
        }
    }

    #[test]
    fn the_density_of_the_samples_has_the_sum_one() {
        // A sum over even directions. All densities together are 1, minus the directions below
        // the surface.
        for (rough, nv) in [(0.5f32, 0.9f32), (0.7, 0.5), (1.0, 0.3)] {
            let r = reflection(1.0, 0.0, rough, nv);
            let n = 40_000;
            let mut sum = 0.0f64;
            for i in 0..n {
                let (u1, z) = hammersley(i, n);
                let (s, c) = (2.0 * PI * u1).sin_cos();
                let q = (1.0 - z * z).sqrt();
                sum += ggx_pdf(r.n, r.v, vec3(q * c, q * s, z), rough * rough) as f64;
            }
            let total = sum / n as f64 * 2.0 * std::f64::consts::PI;
            assert!(total <= 1.005 && total > 0.75, "{rough} {nv}: {total}");
        }
    }

    #[test]
    fn the_model_is_symmetric_for_the_specular_part() {
        let mut a = reflection(0.0, 1.0, 0.4, 0.8);
        a.base = vec3(0.9, 0.5, 0.2);
        let l = vec3(-0.3, 0.5, 0.6).normalized();
        let mut b = a;
        b.v = l;
        // Without the gain for multiple scattering, which depends on the view only.
        let value = |r: &Reflection, l: Vec3| {
            let mut x = Lobes::new(r, Table::get());
            x.gain = Vec3::ONE;
            x.eval(l, 0.0) / r.n.dot(l)
        };
        let (x, y) = (value(&a, l), value(&b, a.v));
        assert!((x - y).max_abs() < 1e-4 * x.max_abs(), "{x:?} {y:?}");
    }

    #[test]
    fn the_exact_fresnel_term_agrees_with_known_values() {
        assert!((fresnel_dielectric(1.0, 1.5) - 0.04).abs() < 1e-6);
        assert_eq!(fresnel_dielectric(0.0, 1.5), 1.0);
        // Total reflection from glass to air starts at 41.8 degrees.
        assert_eq!(fresnel_dielectric(42.0f32.to_radians().cos(), 1.0 / 1.5), 1.0);
        assert!(fresnel_dielectric(41.0f32.to_radians().cos(), 1.0 / 1.5) < 1.0);
        // At Brewster's angle only half of the light can reflect: (rs^2) / 2.
        let b = 1.5f32.atan();
        let rs = ((b - (b.sin() / 1.5).asin()).sin() / (b + (b.sin() / 1.5).asin()).sin()).powi(2);
        assert!((fresnel_dielectric(b.cos(), 1.5) - rs / 2.0).abs() < 1e-5);
    }
}
