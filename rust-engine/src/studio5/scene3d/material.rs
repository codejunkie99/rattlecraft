//! Physically based materials with the metallic-roughness model of glTF 2.0.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::math::{Vec3, vec3};
use super::texture::{Channel, MapRef, color_from_srgb8, color_to_srgb8};

/// The property that a map changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(usize)]
pub enum MapSlot {
    BaseColor,
    Opacity,
    Metallic,
    Roughness,
    Normal,
    /// A height map. White is high.
    Bump,
    Occlusion,
    Emissive,
    Specular,
    SpecularColor,
    Clearcoat,
    ClearcoatRoughness,
    Transmission,
}

pub const MAP_COUNT: usize = 13;
pub const MAP_NAMES: &[&str] = &[
    "baseColor",
    "opacity",
    "metallic",
    "roughness",
    "normal",
    "bump",
    "occlusion",
    "emissive",
    "specular",
    "specularColor",
    "clearcoat",
    "clearcoatRoughness",
    "transmission",
];

impl MapSlot {
    pub const ALL: [MapSlot; MAP_COUNT] = [
        MapSlot::BaseColor,
        MapSlot::Opacity,
        MapSlot::Metallic,
        MapSlot::Roughness,
        MapSlot::Normal,
        MapSlot::Bump,
        MapSlot::Occlusion,
        MapSlot::Emissive,
        MapSlot::Specular,
        MapSlot::SpecularColor,
        MapSlot::Clearcoat,
        MapSlot::ClearcoatRoughness,
        MapSlot::Transmission,
    ];

    pub fn name(self) -> &'static str {
        MAP_NAMES[self as usize]
    }

    pub fn from_name(name: &str) -> Option<MapSlot> {
        MAP_NAMES.iter().position(|n| *n == name).map(|i| MapSlot::ALL[i])
    }

    /// True for maps with colors in sRGB. The other maps have plain numbers.
    pub fn is_color(self) -> bool {
        matches!(self, MapSlot::BaseColor | MapSlot::Emissive | MapSlot::SpecularColor)
    }

    /// True for maps with one number for each pixel.
    pub fn is_scalar(self) -> bool {
        !self.is_color() && self != MapSlot::Normal
    }

    /// The channel in the texture layout of glTF.
    pub fn gltf_channel(self) -> Channel {
        match self {
            MapSlot::Metallic => Channel::B,
            MapSlot::Roughness | MapSlot::ClearcoatRoughness => Channel::G,
            MapSlot::Occlusion | MapSlot::Clearcoat | MapSlot::Transmission => Channel::R,
            MapSlot::Specular => Channel::A,
            _ => Channel::Luminance,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlphaMode {
    #[default]
    Opaque,
    /// Pixels below the limit are not visible.
    Mask,
    Blend,
}

impl AlphaMode {
    pub const NAMES: &'static [&'static str] = &["opaque", "mask", "blend"];
}

/// How the texture coordinates of a map come from the surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Projection {
    #[default]
    Uv,
    /// Three projections along the axes of the object, mixed by the normal. The number is the
    /// size of one repeat in scene units. This works for meshes without UV coordinates.
    Box(f32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Material {
    pub name: String,
    /// Linear light.
    pub base_color: Vec3,
    pub opacity: f32,
    pub metallic: f32,
    /// Perceptual roughness. The GGX alpha is its square.
    pub roughness: f32,
    /// Strength of the reflection of a surface that is not metal (`KHR_materials_specular`).
    pub specular: f32,
    pub specular_color: Vec3,
    pub ior: f32,
    /// Linear light.
    pub emissive: Vec3,
    pub emissive_strength: f32,
    pub normal_scale: f32,
    /// Height of the bump map from black to white, in percent of the size of one repeat.
    pub bump_scale: f32,
    pub occlusion_strength: f32,
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    /// The part of the light that goes through the surface.
    pub transmission: f32,
    /// A thin surface does not bend the light. A solid object does.
    pub thin: bool,
    /// The color of white light after the attenuation distance inside the object.
    pub attenuation_color: Vec3,
    /// 0 means that the inside is clear.
    pub attenuation_distance: f32,
    /// Light reflection at grazing angles, for fabric.
    pub sheen: f32,
    pub sheen_color: Vec3,
    pub sheen_roughness: f32,
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
    /// The base color is the result, without light.
    pub unlit: bool,
    pub projection: Projection,
    pub maps: Maps,
}

/// One optional map for each slot. The project file keeps only the maps that exist.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Maps(pub [Option<MapRef>; MAP_COUNT]);

impl Maps {
    pub fn get(&self, s: MapSlot) -> Option<&MapRef> {
        self.0[s as usize].as_ref()
    }

    pub fn set(&mut self, s: MapSlot, m: Option<MapRef>) {
        self.0[s as usize] = m;
    }

    pub fn iter(&self) -> impl Iterator<Item = (MapSlot, &MapRef)> {
        MapSlot::ALL.into_iter().filter_map(|s| self.get(s).map(|m| (s, m)))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (MapSlot, &mut MapRef)> {
        MapSlot::ALL.into_iter().zip(self.0.iter_mut()).filter_map(|(s, m)| m.as_mut().map(|m| (s, m)))
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }
}

impl Serialize for Maps {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map(self.iter().map(|(k, v)| (k.name(), v)))
    }
}

impl<'de> Deserialize<'de> for Maps {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = std::collections::BTreeMap::<String, MapRef>::deserialize(d)?;
        let mut out = Maps::default();
        for (k, v) in m {
            // A project from a newer version can have more maps.
            if let Some(s) = MapSlot::from_name(&k) {
                out.set(s, Some(v));
            }
        }
        Ok(out)
    }
}

impl Default for Material {
    fn default() -> Self {
        Material {
            name: "Material".into(),
            base_color: vec3(0.6, 0.6, 0.6),
            opacity: 1.0,
            metallic: 0.0,
            roughness: 0.5,
            specular: 1.0,
            specular_color: Vec3::ONE,
            ior: 1.5,
            emissive: Vec3::ZERO,
            emissive_strength: 1.0,
            normal_scale: 1.0,
            bump_scale: 2.0,
            occlusion_strength: 1.0,
            clearcoat: 0.0,
            clearcoat_roughness: 0.03,
            transmission: 0.0,
            thin: false,
            attenuation_color: Vec3::ONE,
            attenuation_distance: 0.0,
            sheen: 0.0,
            sheen_color: Vec3::ONE,
            sheen_roughness: 0.5,
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            double_sided: false,
            unlit: false,
            projection: Projection::Uv,
            maps: Maps::default(),
        }
    }
}

/// The range of each number, for checks of files and commands: key, minimum, maximum.
pub const RANGES: &[(&str, f32, f32)] = &[
    ("opacity", 0.0, 1.0),
    ("metallic", 0.0, 1.0),
    ("roughness", 0.0, 1.0),
    ("specular", 0.0, 1.0),
    ("ior", 1.0, 3.0),
    ("emissiveStrength", 0.0, 10_000.0),
    ("normalScale", -10.0, 10.0),
    ("bumpScale", -100.0, 100.0),
    ("occlusionStrength", 0.0, 1.0),
    ("clearcoat", 0.0, 1.0),
    ("clearcoatRoughness", 0.0, 1.0),
    ("transmission", 0.0, 1.0),
    ("attenuationDistance", 0.0, 1e6),
    ("sheen", 0.0, 1.0),
    ("sheenRoughness", 0.0, 1.0),
    ("alphaCutoff", 0.0, 1.0),
];

impl Material {
    pub fn named(name: impl Into<String>) -> Material {
        Material { name: name.into(), ..Material::default() }
    }

    pub fn number_mut(&mut self, key: &str) -> Option<&mut f32> {
        Some(match key {
            "opacity" => &mut self.opacity,
            "metallic" => &mut self.metallic,
            "roughness" => &mut self.roughness,
            "specular" => &mut self.specular,
            "ior" => &mut self.ior,
            "emissiveStrength" => &mut self.emissive_strength,
            "normalScale" => &mut self.normal_scale,
            "bumpScale" => &mut self.bump_scale,
            "occlusionStrength" => &mut self.occlusion_strength,
            "clearcoat" => &mut self.clearcoat,
            "clearcoatRoughness" => &mut self.clearcoat_roughness,
            "transmission" => &mut self.transmission,
            "attenuationDistance" => &mut self.attenuation_distance,
            "sheen" => &mut self.sheen,
            "sheenRoughness" => &mut self.sheen_roughness,
            "alphaCutoff" => &mut self.alpha_cutoff,
            _ => return None,
        })
    }

    pub fn color_mut(&mut self, key: &str) -> Option<&mut Vec3> {
        Some(match key {
            "baseColor" => &mut self.base_color,
            "emissive" => &mut self.emissive,
            "specularColor" => &mut self.specular_color,
            "attenuationColor" => &mut self.attenuation_color,
            "sheenColor" => &mut self.sheen_color,
            _ => return None,
        })
    }

    /// Moves values from a file into their range. A number that is not finite gets the default.
    pub fn sanitize(&mut self) {
        let mut d = Material::default();
        for &(key, lo, hi) in RANGES {
            if let (Some(v), Some(def)) = (self.number_mut(key), d.number_mut(key)) {
                *v = if v.is_finite() { v.clamp(lo, hi) } else { *def };
            }
        }
        for key in ["baseColor", "emissive", "specularColor", "attenuationColor", "sheenColor"] {
            if let (Some(v), Some(def)) = (self.color_mut(key), d.color_mut(key)) {
                *v = if v.is_finite() { v.clamp(0.0, if key == "emissive" { 1e4 } else { 1.0 }) } else { *def };
            }
        }
        if let Projection::Box(s) = &mut self.projection {
            *s = if s.is_finite() { s.clamp(1e-4, 1e4) } else { 1.0 };
        }
        for m in &mut self.maps.0 {
            if m.as_ref().is_some_and(|m| !m.is_valid()) {
                *m = None;
            }
        }
    }

    /// True if the surface behind this one can be visible.
    pub fn is_see_through(&self) -> bool {
        self.transmission > 0.0 || self.alpha_mode == AlphaMode::Blend
    }

    /// Reflectance of a surface that is not metal, for light along the normal.
    pub fn dielectric_f0(&self) -> f32 {
        let r = (self.ior - 1.0) / (self.ior + 1.0);
        r * r
    }

    /// The numbers and colors for the user interface. Colors are sRGB.
    pub fn to_json(&self) -> Value {
        let mut c = self.clone();
        let mut v = json!({"name": self.name});
        for &(key, _, _) in RANGES {
            v[key] = json!(c.number_mut(key).map(|v| *v));
        }
        for key in ["baseColor", "emissive", "specularColor", "attenuationColor", "sheenColor"] {
            v[key] = json!(c.color_mut(key).map(|v| color_to_srgb8(*v)));
        }
        v["alphaMode"] = json!(self.alpha_mode);
        v["doubleSided"] = json!(self.double_sided);
        v["unlit"] = json!(self.unlit);
        v["thin"] = json!(self.thin);
        v["projection"] = json!(self.projection);
        v["maps"] = json!(self.maps);
        v
    }

    /// Changes the values that `patch` names. Colors are sRGB: `"#rrggbb"` or three bytes.
    pub fn apply_json(&mut self, patch: &Value) -> Result<(), String> {
        let p = crate::studio5::params::Params(patch);
        let mut m = self.clone();
        if let Some(n) = p.str("name")? {
            m.name = n.chars().take(200).collect();
        }
        for &(key, lo, hi) in RANGES {
            if let Some(v) = m.number_mut(key) {
                *v = p.f32(key, *v, lo..=hi)?;
            }
        }
        for key in ["baseColor", "emissive", "specularColor", "attenuationColor", "sheenColor"] {
            if p.has(key)
                && let Some(v) = m.color_mut(key)
            {
                let c = p.color(key, crate::rt_core::color::Rgba8::black())?;
                *v = color_from_srgb8([c.r, c.g, c.b]);
            }
        }
        if let Some(s) = p.str("alphaMode")? {
            m.alpha_mode = match s {
                "opaque" => AlphaMode::Opaque,
                "mask" => AlphaMode::Mask,
                "blend" => AlphaMode::Blend,
                _ => return Err(format!("`alphaMode` must be one of {}", AlphaMode::NAMES.join(", "))),
            };
        } else if p.has("opacity") && m.opacity < 1.0 && m.alpha_mode == AlphaMode::Opaque {
            // An opaque material ignores the opacity. The caller wants to see the change.
            m.alpha_mode = AlphaMode::Blend;
        }
        m.double_sided = p.bool("doubleSided", m.double_sided)?;
        m.unlit = p.bool("unlit", m.unlit)?;
        m.thin = p.bool("thin", m.thin)?;
        match p.str("projection")? {
            None => {}
            Some("uv") => m.projection = Projection::Uv,
            Some("box") => {
                let old = if let Projection::Box(s) = m.projection { s } else { 1.0 };
                m.projection = Projection::Box(old);
            }
            Some(_) => return Err("`projection` must be one of uv, box".into()),
        }
        if let Projection::Box(s) = &mut m.projection {
            *s = p.f32("projectionSize", *s, 0.001..=1000.0)?;
        }
        *self = m;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_keeps_all_values_and_unknown_maps_are_ignored() {
        let mut m = Material::named("Émail");
        m.maps.set(MapSlot::Normal, Some(MapRef::texture(7)));
        m.projection = Projection::Box(0.5);
        m.alpha_mode = AlphaMode::Mask;
        let mut v = serde_json::to_value(&m).unwrap();
        v["maps"]["future"] = v["maps"]["normal"].clone();
        let back: Material = serde_json::from_value(v).unwrap();
        assert_eq!(back, m);
        let empty: Material = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, Material::default());
    }

    #[test]
    fn a_patch_changes_only_its_keys_and_checks_ranges() {
        let mut m = Material::default();
        m.apply_json(&json!({"baseColor": "#ff0000", "roughness": 0.2, "opacity": 0.5})).unwrap();
        assert_eq!((m.base_color, m.roughness, m.metallic), (vec3(1.0, 0.0, 0.0), 0.2, 0.0));
        assert_eq!(m.alpha_mode, AlphaMode::Blend);
        let old = m.clone();
        for bad in [json!({"roughness": 2.0}), json!({"ior": "x"}), json!({"baseColor": 5}), json!({"alphaMode": "none"}), json!({"projection": "x"})]
        {
            assert!(m.apply_json(&bad).is_err());
            assert_eq!(m, old);
        }
    }

    #[test]
    fn values_from_a_file_are_moved_into_their_range() {
        let mut m = Material {
            roughness: f32::NAN,
            ior: 900.0,
            base_color: vec3(f32::INFINITY, 0.0, 0.0),
            emissive: vec3(-1.0, 3.0, 0.0),
            ..Material::default()
        };
        m.maps.set(MapSlot::Bump, Some(MapRef { rotation: f32::NAN, ..MapRef::default() }));
        m.sanitize();
        assert_eq!((m.roughness, m.ior, m.base_color, m.emissive), (0.5, 3.0, Material::default().base_color, vec3(0.0, 3.0, 0.0)));
        assert!(m.maps.is_empty());
    }
}
