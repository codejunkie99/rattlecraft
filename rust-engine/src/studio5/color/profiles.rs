//! Caches for profiles and transforms, and the names of profiles in command parameters.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::builtin::{self, Loaded};
use super::icc::{Intent, Profile, Space, text_of};
use super::transform::{Step, Transform, link};
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// A small cache. It removes the entry that had no use for the longest time.
pub struct Recent<K, V> {
    items: Vec<(K, V)>,
    limit: usize,
}

impl<K: PartialEq, V: Clone> Recent<K, V> {
    pub const fn new(limit: usize) -> Self {
        Recent { items: Vec::new(), limit }
    }

    pub fn get(&mut self, key: &K) -> Option<V> {
        let i = self.items.iter().position(|e| e.0 == *key)?;
        let item = self.items.remove(i);
        let value = item.1.clone();
        self.items.push(item);
        Some(value)
    }

    pub fn put(&mut self, key: K, value: V) {
        self.items.retain(|e| e.0 != key);
        if self.items.len() >= self.limit {
            self.items.remove(0);
        }
        self.items.push((key, value));
    }
}

/// Reads the cache, or makes the value without a lock and stores it. Two threads can make the
/// same value at the same time. This is correct, because the value depends only on the key.
pub fn cached<K: PartialEq, V: Clone>(
    cache: &Mutex<Recent<K, V>>,
    key: K,
    make: impl FnOnce() -> Result<V, String>,
) -> Result<V, String> {
    // A panic in another thread cannot leave a half-written entry, so the data stays valid.
    let lock = || cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = lock().get(&key) {
        return Ok(v);
    }
    let v = make()?;
    lock().put(key, v.clone());
    Ok(v)
}

/// The parsed form of profile bytes. The cache holds the bytes, so their address stays unique.
pub fn load(bytes: &Arc<Vec<u8>>) -> Result<Loaded, String> {
    static CACHE: Mutex<Recent<usize, Loaded>> = Mutex::new(Recent::new(24));
    cached(&CACHE, Arc::as_ptr(bytes) as usize, || {
        Ok(Loaded { bytes: bytes.clone(), profile: Arc::new(Profile::parse(bytes)?) })
    })
}

/// A transform from the cache. The key is the content of the profiles, not their name.
pub fn transform(steps: &[Step]) -> Result<Arc<Transform>, String> {
    type Key = Vec<([u8; 16], Intent, bool)>;
    static CACHE: Mutex<Recent<Key, Arc<Transform>>> = Mutex::new(Recent::new(24));
    let key = steps.iter().map(|s| (s.profile.id, s.intent, s.bpc)).collect();
    cached(&CACHE, key, || link(steps).map(Arc::new))
}

/// The transform between two profiles, from the cache.
pub fn between(from: &Profile, to: &Profile, intent: Intent, bpc: bool) -> Result<Arc<Transform>, String> {
    transform(&[Step { profile: from, intent, bpc }, Step { profile: to, intent, bpc }])
}

/// The profile of the document pixels. A document without a profile uses sRGB.
pub fn document(session: &StudioSession) -> Loaded {
    stored(&session.v5.color.document_profile, &[Space::Rgb, Space::Gray]).unwrap_or_else(|| builtin::get(builtin::SRGB).clone())
}

/// The profile for CMYK output: the press profile of the document, or the working CMYK space.
pub fn press(session: &StudioSession) -> Loaded {
    let color = &session.v5.color;
    stored(&color.press_profile, &[Space::Cmyk]).unwrap_or_else(|| working(session, Space::Cmyk))
}

/// The working space of the color settings for new documents and for conversions.
pub fn working(session: &StudioSession, space: Space) -> Loaded {
    let s = &session.v5.color.settings;
    let own = match space {
        Space::Cmyk => &s.working_cmyk,
        Space::Gray => &s.working_gray,
        _ => &s.working_rgb,
    };
    stored(own, &[space]).unwrap_or_else(|| builtin::get(builtin::default_for(space)).clone())
}

/// Another area or a damaged project can store bytes that are not useful here.
fn stored(bytes: &Option<Arc<Vec<u8>>>, spaces: &[Space]) -> Option<Loaded> {
    let l = load(bytes.as_ref()?).ok()?;
    (spaces.contains(&l.profile.space) && !l.profile.is_link()).then_some(l)
}

/// Letters and digits only, so that `displayP3` and `Display P3` are equal.
fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Finds a profile by the name in a command parameter. The start of a name is sufficient.
pub fn by_name(session: &StudioSession, name: &str) -> Result<Loaded, String> {
    let wanted = plain(name);
    match wanted.as_str() {
        "document" => return Ok(document(session)),
        "press" | "cmyk" | "workingcmyk" => return Ok(press(session)),
        "workingrgb" => return Ok(working(session, Space::Rgb)),
        "workinggray" => return Ok(working(session, Space::Gray)),
        "coated" => return Ok(builtin::get(builtin::COATED).clone()),
        _ => {}
    }
    let names = || builtin::NAMES.iter().map(|n| plain(n));
    let index = names().position(|n| n == wanted).or_else(|| names().position(|n| wanted.len() >= 3 && n.starts_with(&wanted)));
    index
        .map(|i| builtin::get(i).clone())
        .ok_or_else(|| format!("Unknown profile \"{name}\". Use one of these names: {}, or give a file in `path`", builtin::NAMES.join(", ")))
}

/// Reads a profile file through the file policy of the session.
pub fn from_file(session: &StudioSession, path: &str) -> Result<Loaded, String> {
    Loaded::new(session.io.read(path)?).map_err(|e| format!("{path}: {e}"))
}

/// The profile of a command: the file in `path_key`, or the name in `key`, or `default`.
pub fn from_params(session: &StudioSession, p: &Params, key: &str, path_key: &str, default: &str) -> Result<Loaded, String> {
    if let Some(path) = p.str(path_key)?.filter(|s| !s.is_empty()) {
        return from_file(session, path);
    }
    let name = p.str(key)?.unwrap_or(default);
    if plain(name) == "file" {
        return Err(format!("Missing `{path_key}`: the path of the ICC file"));
    }
    by_name(session, name)
}

/// Short data of a profile for command results.
pub fn summary(p: &Profile) -> Value {
    json!({
        "description": p.description,
        "colorSpace": p.space.name(),
        "class": p.class.name(),
        "version": format!("{}.{}.{}", p.version.0, p.version.1, p.version.2),
        "id": p.id.iter().map(|b| format!("{b:02x}")).collect::<String>(),
    })
}

/// All data that the profile window shows.
pub fn details(p: &Profile) -> Value {
    let round = |v: f64| (v * 1e5).round() / 1e5;
    let mut v = summary(p);
    v["connectionSpace"] = json!(p.pcs.name());
    v["bytes"] = json!(p.size);
    v["copyright"] = json!(p.copyright);
    v["defaultIntent"] = json!(p.header_intent.name());
    v["whitePoint"] = json!(p.white.map(round));
    v["model"] = json!(if p.matrix.is_some() {
        "matrix"
    } else if p.gray.is_some() {
        "gray curve"
    } else {
        "table"
    });
    v["canRead"] = json!(p.can_read());
    v["canWrite"] = json!(p.can_write());
    if let Some(m) = &p.matrix {
        // The chromaticities on the real white, not on D50.
        let back = p.adaptation.and_then(|a| super::spaces::invert(&a)).unwrap_or(super::spaces::IDENTITY);
        let xy: Vec<[f64; 2]> = (0..3)
            .map(|c| super::spaces::xyz_to_xy(super::spaces::mul(&back, [m.to_xyz[0][c], m.to_xyz[1][c], m.to_xyz[2][c]])).map(round))
            .collect();
        v["primaries"] = json!(xy);
        v["gamma"] = json!(m.curves.iter().map(|c| c.fitted_gamma().map(|g| (g * 1e3).round() / 1e3)).collect::<Vec<_>>());
    }
    if let Some(g) = &p.gray {
        v["gamma"] = json!(g.fitted_gamma().map(|g| (g * 1e3).round() / 1e3));
    }
    let intents = |t: &[Option<Arc<super::icc::Lut>>; 3]| -> Vec<&str> {
        (0..3).filter(|&i| t[i].is_some()).map(|i| Intent::from_index(i).name()).collect()
    };
    if p.matrix.is_none() && p.gray.is_none() {
        v["readTables"] = json!(intents(&p.to_pcs));
        v["writeTables"] = json!(intents(&p.from_pcs));
    }
    if let Some(c) = p.cicp {
        v["cicp"] = json!(c);
    }
    if !p.chromaticities.is_empty() {
        v["chromaticities"] = json!(p.chromaticities.iter().map(|c| c.map(round)).collect::<Vec<_>>());
    }
    v["tags"] = p.tags.iter().map(|t| json!({"tag": text_of(&t.sig), "type": text_of(&t.kind), "bytes": t.size})).collect();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_keeps_the_entries_in_use() {
        let mut c = Recent::new(2);
        c.put(1, 'a');
        c.put(2, 'b');
        assert_eq!(c.get(&1), Some('a'));
        c.put(3, 'c');
        assert_eq!((c.get(&1), c.get(&2), c.get(&3)), (Some('a'), None, Some('c')));
        c.put(3, 'd');
        assert_eq!((c.items.len(), c.get(&3)), (2, Some('d')));
    }

    #[test]
    fn names_are_tolerant_and_errors_name_the_choices() {
        let s = StudioSession::new_blank("t", 4, 4, crate::rt_core::color::Rgba8::white());
        for (name, want) in [
            ("sRGB", "sRGB (RattleCraft)"),
            ("srgb", "sRGB (RattleCraft)"),
            ("displayP3", "Display P3 (RattleCraft)"),
            ("Adobe RGB", "Compatible with Adobe RGB (1998)"),
            ("ProPhoto", "Compatible with ProPhoto RGB"),
            ("rec2020", "Rec. 2020 (RattleCraft)"),
            ("Document", "sRGB (RattleCraft)"),
        ] {
            assert_eq!(by_name(&s, name).unwrap().profile.description, want);
        }
        for bad in ["", "sr", "no such profile", "é"] {
            assert!(by_name(&s, bad).unwrap_err().contains("Display P3"));
        }
        let file = json!({"profile": "File"});
        assert!(from_params(&s, &Params(&file), "profile", "path", "sRGB").unwrap_err().contains("`path`"));
        assert!(from_file(&s, "/no/such/file.icc").is_err());
    }
}
