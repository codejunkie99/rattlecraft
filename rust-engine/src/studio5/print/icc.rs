//! ICC profiles for output files: a small sRGB profile and a reader for the profile header.

use std::sync::LazyLock;

/// What the header and the description of a profile say.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileInfo {
    /// Device class, for example `prtr` for a printer or `mntr` for a display.
    pub class: [u8; 4],
    /// Color space of the pixels, for example `RGB ` or `CMYK`.
    pub space: [u8; 4],
    pub description: String,
}

impl ProfileInfo {
    /// The number of channels that PDF expects for this profile.
    pub fn channels(&self) -> Option<usize> {
        match &self.space {
            b"GRAY" => Some(1),
            b"RGB " | b"Lab " => Some(3),
            b"CMYK" => Some(4),
            _ => None,
        }
    }
}

fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    let b = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

/// Reads the header of a profile. `None` means that the data is not a usable profile.
pub fn inspect(data: &[u8]) -> Option<ProfileInfo> {
    let size = u32_at(data, 0)?;
    if size < 132 || size > data.len() || data.get(36..40)? != b"acsp" {
        return None;
    }
    let tags = u32_at(data, 128)?;
    if tags == 0 || tags > 1000 {
        return None;
    }
    let mut description = String::new();
    for i in 0..tags {
        let at = 132 + i * 12;
        let (start, len) = (u32_at(data, at + 4)?, u32_at(data, at + 8)?);
        let body = data.get(start..start.checked_add(len)?)?;
        if data.get(at..at + 4)? == b"desc" {
            description = text(body).unwrap_or_default();
        }
    }
    let four = |at: usize| Some([*data.get(at)?, *data.get(at + 1)?, *data.get(at + 2)?, *data.get(at + 3)?]);
    Some(ProfileInfo { class: four(12)?, space: four(16)?, description })
}

/// The text of a `desc` tag (version 2) or an `mluc` tag (version 4).
fn text(tag: &[u8]) -> Option<String> {
    let clean = |s: String| s.trim_matches(char::from(0)).trim().to_string();
    match tag.get(0..4)? {
        b"desc" => {
            let n = u32_at(tag, 8)?;
            let s = tag.get(12..12usize.checked_add(n)?)?;
            Some(clean(String::from_utf8_lossy(s).into_owned()))
        }
        b"mluc" => {
            // The first record is the language that a reader without a preference uses.
            let (len, start) = (u32_at(tag, 20)?, u32_at(tag, 24)?);
            let s = tag.get(start..start.checked_add(len)?)?;
            let units: Vec<u16> = s.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
            Some(clean(String::from_utf16_lossy(&units)))
        }
        b"text" => Some(clean(String::from_utf8_lossy(tag.get(8..)?).into_owned())),
        _ => None,
    }
}

/// An ICC version 2 display profile with the sRGB primaries and the sRGB transfer curve.
pub fn srgb() -> &'static [u8] {
    static PROFILE: LazyLock<Vec<u8>> = LazyLock::new(build_srgb);
    &PROFILE
}

/// Points of the transfer curve. With 4096 points the largest error at any 8-bit value is
/// below 0.02 of one 8-bit step.
const CURVE: usize = 4096;

fn build_srgb() -> Vec<u8> {
    let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let xyz = |v: [f64; 3]| {
        let mut t = b"XYZ \0\0\0\0".to_vec();
        v.iter().for_each(|c| t.extend_from_slice(&fixed(*c)));
        t
    };
    let mut desc = b"desc\0\0\0\0".to_vec();
    let name = b"sRGB\0";
    desc.extend_from_slice(&(name.len() as u32).to_be_bytes());
    desc.extend_from_slice(name);
    // No Unicode text and no Macintosh text: 4 + 4 + 2 + 1 + 67 bytes.
    desc.extend_from_slice(&[0; 78]);
    let mut copyright = b"text\0\0\0\0".to_vec();
    copyright.extend_from_slice(b"No copyright\0");
    let mut curve = b"curv\0\0\0\0".to_vec();
    curve.extend_from_slice(&(CURVE as u32).to_be_bytes());
    for i in 0..CURVE {
        let v = to_linear(i as f64 / (CURVE - 1) as f64);
        curve.extend_from_slice(&((v * 65535.0).round() as u16).to_be_bytes());
    }
    // The primaries of IEC 61966-2-1 with the Bradford adaptation from D65 to D50.
    let tags: [(&[u8; 4], Vec<u8>); 7] = [
        (b"desc", desc),
        (b"cprt", copyright),
        (b"wtpt", xyz([0.9642, 1.0, 0.8249])),
        (b"rXYZ", xyz([0.43607, 0.22249, 0.01392])),
        (b"gXYZ", xyz([0.38515, 0.71687, 0.09708])),
        (b"bXYZ", xyz([0.14307, 0.06061, 0.71410])),
        (b"rTRC", curve),
    ];
    let count = tags.len() + 2;
    let mut table = (count as u32).to_be_bytes().to_vec();
    let mut body = Vec::new();
    let start = 128 + 4 + count * 12;
    for (name, data) in &tags {
        let entry = [((start + body.len()) as u32).to_be_bytes(), (data.len() as u32).to_be_bytes()].concat();
        // The three channels use the same curve.
        let names: &[&[u8; 4]] = if *name == b"rTRC" { &[b"rTRC", b"gTRC", b"bTRC"] } else { &[name] };
        for n in names {
            table.extend_from_slice(*n);
            table.extend_from_slice(&entry);
        }
        body.extend_from_slice(data);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    let mut head = vec![0u8; 128];
    head[0..4].copy_from_slice(&((start + body.len()) as u32).to_be_bytes());
    head[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    head[12..24].copy_from_slice(b"mntrRGB XYZ ");
    // A fixed date (year, month, day, hour, minute, second), so the bytes never change.
    for (i, v) in [2024u16, 1, 1, 0, 0, 0].into_iter().enumerate() {
        head[24 + i * 2..26 + i * 2].copy_from_slice(&v.to_be_bytes());
    }
    head[36..40].copy_from_slice(b"acsp");
    for (i, v) in [0.9642, 1.0, 0.8249].into_iter().enumerate() {
        head[68 + i * 4..72 + i * 4].copy_from_slice(&fixed(v));
    }
    [head, table, body].concat()
}

/// The sRGB transfer curve: encoded value to linear light.
pub fn to_linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// Linear light to the encoded value.
pub fn to_encoded(v: f64) -> f64 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A profile with a header, one description and the given color space.
    pub fn stub(class: &[u8; 4], space: &[u8; 4], name: &str) -> Vec<u8> {
        let mut desc = b"desc\0\0\0\0".to_vec();
        desc.extend_from_slice(&(name.len() as u32 + 1).to_be_bytes());
        desc.extend_from_slice(name.as_bytes());
        desc.push(0);
        let mut p = vec![0u8; 128];
        p[12..16].copy_from_slice(class);
        p[16..20].copy_from_slice(space);
        p[36..40].copy_from_slice(b"acsp");
        p.extend_from_slice(&1u32.to_be_bytes());
        p.extend_from_slice(b"desc");
        p.extend_from_slice(&144u32.to_be_bytes());
        p.extend_from_slice(&(desc.len() as u32).to_be_bytes());
        p.extend_from_slice(&desc);
        let n = p.len() as u32;
        p[0..4].copy_from_slice(&n.to_be_bytes());
        p
    }

    #[test]
    fn the_built_in_profile_is_complete() {
        let p = srgb();
        let info = inspect(p).unwrap();
        assert_eq!((&info.class, &info.space, info.channels()), (b"mntr", b"RGB ", Some(3)));
        assert_eq!(info.description, "sRGB");
        // The columns of the matrix add up to the white point D50.
        let value = |tag: &[u8; 4], i: usize| {
            let at = p[132..].chunks(12).position(|e| &e[0..4] == tag).unwrap() * 12 + 132;
            let start = u32_at(p, at + 4).unwrap() + 8 + i * 4;
            i32::from_be_bytes(p[start..start + 4].try_into().unwrap()) as f64 / 65536.0
        };
        for (i, white) in [0.9642, 1.0, 0.8249].into_iter().enumerate() {
            let sum = value(b"rXYZ", i) + value(b"gXYZ", i) + value(b"bXYZ", i);
            assert!((sum - white).abs() < 3e-4, "{i}: {sum}");
        }
    }

    #[test]
    fn the_transfer_curves_are_inverse() {
        for i in 0..=1000 {
            let v = i as f64 / 1000.0;
            assert!((to_encoded(to_linear(v)) - v).abs() < 1e-7, "{v}");
        }
        assert!((to_linear(0.5) - 0.214_041_14).abs() < 1e-7);
    }

    #[test]
    fn damaged_profiles_do_not_cause_a_panic() {
        let good = stub(b"prtr", b"CMYK", "Press Ω");
        let info = inspect(&good).unwrap();
        assert_eq!((info.channels(), info.description.as_str()), (Some(4), "Press Ω"));
        for n in 0..good.len() {
            assert!(inspect(&good[..n]).is_none(), "{n}");
        }
        for i in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[i] ^= 1 << bit;
                let _ = inspect(&bad);
            }
        }
        assert!(inspect(b"").is_none());
    }

    #[test]
    fn version_4_descriptions_are_utf_16() {
        let mut tag = b"mluc\0\0\0\0".to_vec();
        for v in [1u32, 12] {
            tag.extend_from_slice(&v.to_be_bytes());
        }
        tag.extend_from_slice(b"enUS");
        let name: Vec<u8> = "Größe".encode_utf16().flat_map(u16::to_be_bytes).collect();
        for v in [name.len() as u32, 28] {
            tag.extend_from_slice(&v.to_be_bytes());
        }
        tag.extend_from_slice(&name);
        assert_eq!(text(&tag).as_deref(), Some("Größe"));
        for n in 0..tag.len() {
            let _ = text(&tag[..n]);
        }
    }
}
