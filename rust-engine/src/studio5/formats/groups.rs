//! The block with preset groups at the end of newer Photoshop preset files.
//!
//! The block has the signature `8BIM`, the key `phry`, a length and a descriptor with the list
//! `hierarchy`. An entry with a name starts a group, an entry of a group end closes it, and
//! each other entry stands for the next preset of the file. Adobe does not publish this
//! block. The reader uses it only if its number of presets agrees with the file.

use super::bytes::Reader;
use crate::studio5::descriptor::{Descriptor, Item};

/// Finds the groups for `count` presets. Returns the group name of each preset. Presets
/// outside all groups have an empty name.
pub fn read(rest: &[u8], count: usize) -> Option<Vec<String>> {
    let at = rest.windows(8).take(64).position(|w| w == b"8BIMphry")?;
    let mut r = Reader::new(&rest[at + 8..], "preset");
    let n = r.u32be().ok()? as usize;
    let (d, _) = Descriptor::parse_versioned(r.take(n).ok()?).ok()?;
    let mut out = Vec::new();
    let mut open: Vec<String> = Vec::new();
    for item in d.list("hierarchy")? {
        let Item::Descriptor(e) = item else { return None };
        let class = e.class.to_ascii_lowercase();
        if let Some(name) = e.text("Nm  ") {
            open.push(plain_name(name));
        } else if class.contains("end") {
            open.pop()?;
        } else {
            out.push(open.last().cloned().unwrap_or_default());
        }
    }
    (out.len() == count && open.is_empty()).then_some(out)
}

/// Removes the key of a localized name: `$$$/Path/Name=Name` becomes `Name`.
pub fn plain_name(s: &str) -> String {
    match s.strip_prefix("$$$/").and_then(|r| r.split_once('=')) {
        Some((_, name)) => name.to_string(),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_apply_only_if_the_counts_agree() {
        let entry = |class: &str, name: Option<&str>| {
            let d = Descriptor::new(class);
            Item::Descriptor(match name {
                Some(n) => d.with("Nm  ", Item::Text(n.into())),
                None => d,
            })
        };
        let list = vec![
            entry("Grup", Some("$$$/Presets/Basics=Basics")),
            entry("preset", None),
            entry("preset", None),
            entry("groupEnd", None),
            entry("preset", None),
        ];
        let mut body = Vec::new();
        Descriptor::new("null").with("hierarchy", Item::List(list)).write_versioned(&mut body);
        let mut data = b"\0\08BIMphry".to_vec();
        data.extend_from_slice(&(body.len() as u32).to_be_bytes());
        data.extend_from_slice(&body);
        assert_eq!(read(&data, 3), Some(vec!["Basics".into(), "Basics".into(), String::new()]));
        assert_eq!(read(&data, 4), None);
        for n in 0..data.len() {
            assert_eq!(read(&data[..n], 3), None);
        }
        assert_eq!(plain_name("a=b"), "a=b");
    }
}
