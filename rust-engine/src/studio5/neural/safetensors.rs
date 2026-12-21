//! The `safetensors` file format: the length of the header, a JSON header with the name, type,
//! shape and place of each tensor, and then the data.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value, json};

use super::graph::{Weight, Weights};

/// The format permits a header of 100 MB. The networks here have at most 4096 layers, so a
/// larger header than this one is an error or an attack.
pub const MAX_HEADER: usize = 16 << 20;
const MAX_DIMS: usize = 8;
const METADATA: &str = "__metadata__";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataType {
    F32,
    F16,
    /// The upper half of a 32-bit value.
    Bf16,
    /// Integers from -127 to 127. A tensor with the name `<name>.scale` has the factors: one
    /// for the complete tensor or one for each index of the first dimension.
    I8,
}

impl DataType {
    pub const ALL: [DataType; 4] = [DataType::F32, DataType::F16, DataType::Bf16, DataType::I8];

    pub fn name(self) -> &'static str {
        match self {
            DataType::F32 => "F32",
            DataType::F16 => "F16",
            DataType::Bf16 => "BF16",
            DataType::I8 => "I8",
        }
    }

    pub fn size(self) -> usize {
        match self {
            DataType::F32 => 4,
            DataType::F16 | DataType::Bf16 => 2,
            DataType::I8 => 1,
        }
    }
}

/// The entries of the header in file order. A JSON map would hide a name that occurs two times.
struct Header(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Header {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = Header;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Header, A::Error> {
                let mut out = Vec::new();
                while let Some(entry) = map.next_entry::<String, Value>()? {
                    out.push(entry);
                }
                Ok(Header(out))
            }
        }
        d.deserialize_map(Entries)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Contents {
    pub weights: Weights,
    pub metadata: BTreeMap<String, String>,
}

fn damaged(what: impl fmt::Display) -> String {
    format!("The safetensors file is damaged: {what}")
}

fn unsigned_list(v: Option<&Value>, max: usize) -> Option<Vec<usize>> {
    let list = v?.as_array().filter(|l| l.len() <= max)?;
    list.iter().map(|n| n.as_u64().and_then(|n| usize::try_from(n).ok())).collect()
}

/// Reads all tensors as 32-bit values. The data must follow the header without gaps.
pub fn read(bytes: &[u8]) -> Result<Contents, String> {
    let (length, rest) = bytes.split_first_chunk::<8>().ok_or_else(|| damaged("it is too short"))?;
    let length = u64::from_le_bytes(*length);
    if length > MAX_HEADER as u64 {
        return Err(damaged(format!("the header has {length} bytes, and the limit is {MAX_HEADER}")));
    }
    let (header, data) = rest.split_at_checked(length as usize).ok_or_else(|| damaged("the header is not complete"))?;
    if header.first() != Some(&b'{') {
        return Err(damaged("the header does not start with a JSON object"));
    }
    let Header(entries) = serde_json::from_slice(header).map_err(|e| damaged(format!("the header is not correct JSON: {e}")))?;
    let mut out = Contents::default();
    let mut names = BTreeSet::new();
    let mut tensors = Vec::with_capacity(entries.len());
    for (name, v) in entries {
        if !names.insert(name.clone()) {
            return Err(damaged(format!("the name \"{name}\" occurs two times")));
        }
        if name == METADATA {
            let map = v.as_object().ok_or_else(|| damaged("the metadata is not an object"))?;
            for (key, text) in map {
                let text = text.as_str().ok_or_else(|| damaged(format!("the metadata \"{key}\" is not text")))?;
                out.metadata.insert(key.clone(), text.to_string());
            }
            continue;
        }
        let kind = v.get("dtype").and_then(Value::as_str).ok_or_else(|| damaged(format!("\"{name}\" has no type")))?;
        let kind = DataType::ALL
            .into_iter()
            .find(|k| k.name() == kind)
            .ok_or_else(|| format!("The tensor \"{name}\" has the type {kind}. This program reads F32, F16, BF16 and I8"))?;
        let shape = unsigned_list(v.get("shape"), MAX_DIMS).ok_or_else(|| damaged(format!("\"{name}\" has no correct shape")))?;
        let place = unsigned_list(v.get("data_offsets"), 2).filter(|p| p.len() == 2 && p[0] <= p[1]);
        let place = place.ok_or_else(|| damaged(format!("\"{name}\" has no correct offsets")))?;
        let size = shape.iter().try_fold(kind.size(), |n, d| n.checked_mul(*d));
        if size != Some(place[1] - place[0]) {
            return Err(damaged(format!("the size of \"{name}\" does not agree with its shape")));
        }
        tensors.push((place[0], place[1], name, kind, shape));
    }
    tensors.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let mut end = 0;
    let mut integers = Vec::new();
    for (start, stop, name, kind, shape) in tensors {
        if start != end {
            return Err(damaged(format!("the data of \"{name}\" does not start at the end of the tensor before it")));
        }
        end = stop;
        let part = data.get(start..stop).ok_or_else(|| damaged(format!("the data of \"{name}\" is not complete")))?;
        let two = |p: &[u8]| u16::from_le_bytes([p[0], p[1]]);
        let values: Vec<f32> = match kind {
            DataType::F32 => part.chunks_exact(4).map(|p| f32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect(),
            DataType::F16 => part.chunks_exact(2).map(|p| half_to_float(two(p))).collect(),
            DataType::Bf16 => part.chunks_exact(2).map(|p| f32::from_bits((two(p) as u32) << 16)).collect(),
            DataType::I8 => {
                integers.push(name.clone());
                part.iter().map(|b| *b as i8 as f32).collect()
            }
        };
        out.weights.insert(name, Weight { shape, data: Arc::new(values) });
    }
    if end != data.len() {
        return Err(damaged("the data is longer than the tensors"));
    }
    for name in integers {
        let Some(factors) = out.weights.remove(&format!("{name}.scale")) else { continue };
        let Some(w) = out.weights.get_mut(&name) else { continue };
        let rows = w.shape.first().copied().unwrap_or(1);
        let n = factors.data.len();
        if n != 1 && n != rows {
            return Err(damaged(format!("\"{name}.scale\" has {n} values. It must have 1 or {rows}")));
        }
        let part = (w.data.len() / n.max(1)).max(1);
        let values = w.data.chunks(part).zip(factors.data.iter()).flat_map(|(row, f)| row.iter().map(move |v| v * f)).collect();
        w.data = Arc::new(values);
    }
    Ok(out)
}

/// Writes the tensors with the type `kind`. The type I8 also writes the factors.
pub fn write(tensors: &[(&str, &[usize], &[f32])], kind: DataType, metadata: &BTreeMap<String, String>) -> Result<Vec<u8>, String> {
    let mut parts: Vec<(String, DataType, Vec<usize>, Vec<u8>)> = Vec::new();
    for &(name, shape, values) in tensors {
        if shape.len() > MAX_DIMS || shape.iter().try_fold(1usize, |n, d| n.checked_mul(*d)) != Some(values.len()) {
            return Err(format!("The shape of the tensor \"{name}\" does not agree with its {} values", values.len()));
        }
        let data = match kind {
            DataType::F32 => values.iter().flat_map(|v| v.to_le_bytes()).collect(),
            DataType::F16 => values.iter().flat_map(|v| float_to_half(*v).to_le_bytes()).collect(),
            DataType::Bf16 => values.iter().flat_map(|v| float_to_bf16(*v).to_le_bytes()).collect(),
            DataType::I8 => {
                let rows = if shape.len() > 1 { shape[0].max(1) } else { 1 };
                let part = (values.len() / rows).max(1);
                let factors: Vec<f32> = (0..rows)
                    .map(|r| {
                        let row = values.get(r * part..(r + 1) * part).unwrap_or(&[]);
                        let largest = row.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                        if largest > 0.0 && largest.is_finite() { largest / 127.0 } else { 1.0 }
                    })
                    .collect();
                let data = values.iter().enumerate().map(|(i, v)| (v / factors[i / part]).round() as i8 as u8).collect();
                let bytes = factors.iter().flat_map(|v| v.to_le_bytes()).collect();
                parts.push((format!("{name}.scale"), DataType::F32, vec![rows], bytes));
                data
            }
        };
        parts.push((name.to_string(), kind, shape.to_vec(), data));
    }
    // Large types come first, so each tensor starts at a multiple of its type size.
    parts.sort_by_key(|p| std::cmp::Reverse(p.1.size()));
    let mut header = Map::new();
    if !metadata.is_empty() {
        header.insert(METADATA.into(), json!(metadata));
    }
    let mut end = 0;
    for (name, kind, shape, data) in &parts {
        let v = json!({"dtype": kind.name(), "shape": shape, "data_offsets": [end, end + data.len()]});
        if name == METADATA || header.insert(name.clone(), v).is_some() {
            return Err(format!("The tensor name \"{name}\" occurs two times or is not permitted"));
        }
        end += data.len();
    }
    let mut header = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    // Spaces after the header put the data at a multiple of 8 bytes.
    header.resize(header.len().next_multiple_of(8), b' ');
    if header.len() > MAX_HEADER {
        return Err("The header of the safetensors file is too large".into());
    }
    let mut out = Vec::with_capacity(8 + header.len() + end);
    out.extend((header.len() as u64).to_le_bytes());
    out.extend(header);
    parts.iter().for_each(|p| out.extend(&p.3));
    Ok(out)
}

pub fn half_to_float(h: u16) -> f32 {
    let sign = (h as u32 & 0x8000) << 16;
    let (exponent, fraction) = ((h as u32 >> 10) & 0x1f, h as u32 & 0x3ff);
    let bits = match exponent {
        0 => (fraction as f32 * 2f32.powi(-24)).to_bits(),
        31 => 0x7f80_0000 | fraction << 13,
        _ => (exponent + 112) << 23 | fraction << 13,
    };
    f32::from_bits(sign | bits)
}

/// The nearest 16-bit value. A value in the middle goes to the even neighbour.
pub fn float_to_half(v: f32) -> u16 {
    let sign = (v.to_bits() >> 16) as u16 & 0x8000;
    let a = v.abs();
    if v.is_nan() {
        return sign | 0x7e00;
    }
    if a >= 65520.0 {
        return sign | 0x7c00;
    }
    // The exponent of the value, or of the smallest normal 16-bit value.
    let e = ((a.to_bits() >> 23) as i32 - 127).max(-14);
    let steps = (a * 2f32.powi(10 - e)).round_ties_even() as u16;
    sign | ((((e + 14) as u16) << 10) + steps)
}

fn float_to_bf16(v: f32) -> u16 {
    let bits = v.to_bits();
    if v.is_nan() {
        return (bits >> 16) as u16 | 0x40;
    }
    ((bits + 0x7fff + ((bits >> 16) & 1)) >> 16) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Vec<u8> {
        let header = br#"{"b":{"dtype":"F16","shape":[2],"data_offsets":[4,8]},"a":{"dtype":"F32","shape":[],"data_offsets":[0,4]},"__metadata__":{"k":"\u00e4"}}"#;
        let mut out = (header.len() as u64).to_le_bytes().to_vec();
        out.extend(header);
        out.extend(1.5f32.to_le_bytes());
        out.extend([0x00, 0x3c, 0x00, 0xc0]);
        out
    }

    fn with_header(header: &str, data: &[u8]) -> Vec<u8> {
        let mut out = (header.len() as u64).to_le_bytes().to_vec();
        out.extend(header.as_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn a_known_file_gives_the_known_values() {
        let c = read(&example()).unwrap();
        assert_eq!(*c.weights["a"].data, vec![1.5]);
        assert_eq!(c.weights["a"].shape, Vec::<usize>::new());
        assert_eq!(*c.weights["b"].data, vec![1.0, -2.0]);
        assert_eq!(c.metadata["k"], "ä");
    }

    #[test]
    fn all_16_bit_values_convert_and_convert_back() {
        assert_eq!(half_to_float(0x3555), 0.333_251_95);
        assert_eq!(half_to_float(0x0001), 5.960_464_5e-8);
        assert_eq!(half_to_float(0x7bff), 65504.0);
        assert_eq!([float_to_half(65519.9), float_to_half(65520.0), float_to_half(-1e-9)], [0x7bff, 0x7c00, 0x8000]);
        // 1 + 1/2048 is in the middle of two values, and 1.0 is the even one.
        assert_eq!([float_to_half(1.0 + 1.0 / 2048.0), float_to_half(1.0 + 3.0 / 2048.0)], [0x3c00, 0x3c02]);
        for h in 0..=u16::MAX {
            let v = half_to_float(h);
            if v.is_nan() {
                assert!(half_to_float(float_to_half(v)).is_nan());
            } else {
                assert_eq!(float_to_half(v), h);
            }
        }
        assert_eq!([float_to_bf16(1.0), float_to_bf16(-2.5), float_to_bf16(f32::INFINITY)], [0x3f80, 0xc020, 0x7f80]);
    }

    #[test]
    fn every_type_gives_the_values_back_with_its_precision() {
        let values: Vec<f32> = (0..24).map(|i| (i as f32 - 11.0) * 0.137).collect();
        let list = [("wörter", [4, 6].as_slice(), values.as_slice()), ("one", &[1], &[0.25]), ("none", &[0, 3], &[])];
        for (kind, error) in [(DataType::F32, 0.0), (DataType::F16, 1e-3), (DataType::Bf16, 8e-3), (DataType::I8, 7e-3)] {
            let bytes = write(&list, kind, &[("license".to_string(), "x".to_string())].into()).unwrap();
            let c = read(&bytes).unwrap();
            assert_eq!(c.weights.len(), 3, "{kind:?}");
            assert_eq!(c.weights["wörter"].shape, [4, 6]);
            assert_eq!(c.metadata["license"], "x");
            for (a, b) in c.weights["wörter"].data.iter().zip(&values) {
                assert!((a - b).abs() <= error, "{kind:?}: {a} {b}");
            }
        }
    }

    #[test]
    fn a_part_of_a_file_is_an_error() {
        let bytes = example();
        for n in 0..bytes.len() {
            assert!(read(&bytes[..n]).is_err(), "{n} bytes");
        }
        let mut long = bytes.clone();
        long.push(0);
        assert!(read(&long).is_err());
    }

    #[test]
    fn a_changed_byte_never_stops_the_program() {
        let bytes = example();
        for i in 0..bytes.len() {
            for bit in 0..8 {
                let mut b = bytes.clone();
                b[i] ^= 1 << bit;
                let _ = read(&b);
            }
        }
    }

    #[test]
    fn wrong_headers_have_clear_errors() {
        let t = |s: &str, o: &str| format!(r#"{{"x":{{"dtype":"F32","shape":{s},"data_offsets":{o}}}}}"#);
        for (header, data, text) in [
            (t("[1]", "[0,4]").replace("F32", "I64"), 4, "I64"),
            (t("[2]", "[0,4]"), 4, "shape"),
            (t("[1]", "[4,8]"), 8, "does not start"),
            (t("[1]", "[4,0]"), 4, "offsets"),
            (t("[-1]", "[0,4]"), 4, "shape"),
            (t("[18446744073709551615,2]", "[0,4]"), 4, "shape"),
            (t("[4294967296,4294967296,4]", "[0,0]"), 0, "shape"),
            (t("[1]", "[0,4]").replace("}}", r#"},"x":{"dtype":"F32","shape":[1],"data_offsets":[4,8]}}"#), 8, "two times"),
            (r#"{"__metadata__":{"a":1}}"#.into(), 0, "metadata"),
            ("[]".into(), 0, "JSON object"),
            ("{".into(), 0, "JSON"),
        ] {
            let e = read(&with_header(&header, &vec![0; data])).unwrap_err();
            assert!(e.contains(text), "{header}: {e}");
        }
        let mut large = u64::MAX.to_le_bytes().to_vec();
        large.extend(b"{}");
        assert!(read(&large).unwrap_err().contains("limit"));
    }

    #[test]
    fn the_writer_refuses_wrong_shapes_and_equal_names() {
        assert!(write(&[("a", &[2], &[1.0])], DataType::F32, &BTreeMap::new()).is_err());
        assert!(write(&[("a", &[1], &[1.0]), ("a", &[1], &[1.0])], DataType::F16, &BTreeMap::new()).is_err());
    }
}
