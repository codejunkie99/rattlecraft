//! Photoshop action descriptors: the structured data in PSD layer blocks and in the preset
//! files `.asl`, `.grd` (version 5) and `.abr` (version 6 and later).
//!
//! [`Descriptor`] is a simple form of the data. It does not keep some details of the file, for
//! example the two ways to write an id with 4 characters. [`patch`] changes a descriptor in its
//! binary form, and all parts without a change keep their bytes.

use std::collections::HashSet;

/// Limits against damaged files.
const MAX_DEPTH: u32 = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Descriptor(Descriptor),
    List(Vec<Item>),
    Double(f64),
    /// Unit key such as `#Pxl`, `#Prc` or `#Ang`, and the value.
    Unit([u8; 4], f64),
    UnitList([u8; 4], Vec<f64>),
    Text(String),
    /// Type id and value id.
    Enum(String, String),
    Int(i32),
    Large(i64),
    Bool(bool),
    /// Name and class id.
    Class(String, String),
    Alias(Vec<u8>),
    Raw(Vec<u8>),
    Reference(Vec<RefItem>),
    /// A list of objects in columns: the number of objects, and for each key the values of all
    /// objects. The mesh of a warp has this form.
    ObjectArray(u32, Descriptor),
    /// A file path in the form of the platform.
    Path(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum RefItem {
    Property { name: String, class: String, key: String },
    Class { name: String, class: String },
    Enum { name: String, class: String, kind: String, value: String },
    Offset { name: String, class: String, offset: u32 },
    Identifier(u32),
    Index(u32),
    Name { name: String, class: String, value: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Descriptor {
    pub name: String,
    pub class: String,
    /// Items in file order. A key can have trailing spaces, for example `"Scl "`.
    pub items: Vec<(String, Item)>,
}

impl Descriptor {
    pub fn new(class: &str) -> Self {
        Self { name: String::new(), class: class.into(), items: Vec::new() }
    }

    pub fn with(mut self, key: &str, item: Item) -> Self {
        self.items.push((key.into(), item));
        self
    }

    /// Replaces the item with this key, or adds it at the end.
    pub fn set(&mut self, key: &str, item: Item) {
        match self.items.iter_mut().find(|(k, _)| k == key) {
            Some(i) => i.1 = item,
            None => self.items.push((key.into(), item)),
        }
    }

    pub fn get(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn descriptor(&self, key: &str) -> Option<&Descriptor> {
        match self.get(key)? {
            Item::Descriptor(d) => Some(d),
            _ => None,
        }
    }

    pub fn list(&self, key: &str) -> Option<&[Item]> {
        match self.get(key)? {
            Item::List(v) => Some(v),
            _ => None,
        }
    }

    /// A number of any numeric type. The unit is ignored.
    pub fn number(&self, key: &str) -> Option<f64> {
        match self.get(key)? {
            Item::Double(v) | Item::Unit(_, v) => Some(*v),
            Item::Int(v) => Some(*v as f64),
            Item::Large(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Item::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Item::Text(v) => Some(v),
            _ => None,
        }
    }

    /// The value id of an enumeration.
    pub fn enumeration(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Item::Enum(_, v) => Some(v),
            _ => None,
        }
    }

    /// Reads a descriptor from the start of `data`. Returns the descriptor and its length.
    pub fn parse(data: &[u8]) -> Result<(Descriptor, usize), String> {
        let mut r = Reader { data, pos: 0 };
        let d = r.descriptor(0)?;
        Ok((d, r.pos))
    }

    /// Reads a descriptor with the leading version number 16, as PSD layer blocks store it.
    pub fn parse_versioned(data: &[u8]) -> Result<(Descriptor, usize), String> {
        let mut r = Reader { data, pos: 0 };
        let version = r.u32()?;
        if version != 16 {
            return Err(format!("Unsupported descriptor version {version}"));
        }
        let d = r.descriptor(0)?;
        Ok((d, r.pos))
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        unicode(out, &self.name);
        id(out, &self.class);
        out.extend_from_slice(&(self.items.len() as u32).to_be_bytes());
        for (key, item) in &self.items {
            id(out, key);
            write_item(out, item);
        }
    }

    pub fn write_versioned(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&16u32.to_be_bytes());
        self.write(out);
    }
}

/// Changes the binary descriptor at the start of `data` by the difference between `base` and
/// `new`. Items that are equal in both, and items that both do not have, keep their bytes.
///
/// A caller that understands only some of the items reads `data` into its own type, and writes
/// this type into `base` before a change and into `new` after the change.
pub fn patch(data: &[u8], base: &Descriptor, new: &Descriptor) -> Result<Vec<u8>, String> {
    let mut r = Reader { data, pos: 0 };
    let mut out = Vec::with_capacity(data.len());
    patch_descriptor(&mut r, base, new, &mut out, 0)?;
    Ok(out)
}

/// [`patch`] for data that starts with the version number 16.
pub fn patch_versioned(data: &[u8], base: &Descriptor, new: &Descriptor) -> Result<Vec<u8>, String> {
    let mut out = 16u32.to_be_bytes().to_vec();
    if data.get(..4) != Some(&out[..]) {
        return Err("Unsupported descriptor version".into());
    }
    out.extend(patch(&data[4..], base, new)?);
    Ok(out)
}

fn patch_descriptor(r: &mut Reader, base: &Descriptor, new: &Descriptor, out: &mut Vec<u8>, depth: u32) -> Result<(), String> {
    let data = r.data;
    let mut at = r.pos;
    r.unicode()?;
    match base.name == new.name {
        true => out.extend_from_slice(&data[at..r.pos]),
        false => unicode(out, &new.name),
    }
    at = r.pos;
    r.id()?;
    match base.class == new.class {
        true => out.extend_from_slice(&data[at..r.pos]),
        false => id(out, &new.class),
    }
    let n = r.count(8)?;
    let count_at = out.len();
    let mut count = 0u32;
    out.extend_from_slice(&[0; 4]);
    let mut seen = HashSet::new();
    for _ in 0..n {
        at = r.pos;
        let key = r.id()?;
        match (base.get(&key), new.get(&key)) {
            (a, b) if a == b => {
                r.item(depth + 1)?;
                out.extend_from_slice(&data[at..r.pos]);
                count += 1;
            }
            (a, Some(b)) => {
                out.extend_from_slice(&data[at..r.pos]);
                patch_item(r, a, b, out, depth + 1)?;
                count += 1;
            }
            (_, None) => {
                r.item(depth + 1)?;
            }
        }
        seen.insert(key);
    }
    for (key, item) in &new.items {
        if !seen.contains(key) && base.get(key) != Some(item) {
            id(out, key);
            write_item(out, item);
            count += 1;
        }
    }
    out[count_at..count_at + 4].copy_from_slice(&count.to_be_bytes());
    Ok(())
}

fn patch_item(r: &mut Reader, base: Option<&Item>, new: &Item, out: &mut Vec<u8>, depth: u32) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("The descriptor is nested too deep".into());
    }
    let (data, start) = (r.data, r.pos);
    let kind: [u8; 4] = r.array()?;
    match (&kind, base, new) {
        (b"Objc" | b"GlbO", Some(Item::Descriptor(a)), Item::Descriptor(b)) => {
            out.extend_from_slice(&kind);
            return patch_descriptor(r, a, b, out, depth + 1);
        }
        (b"VlLs", Some(Item::List(a)), Item::List(b)) if r.count(4)? == a.len() => {
            out.extend_from_slice(&kind);
            out.extend_from_slice(&(b.len() as u32).to_be_bytes());
            for (i, old) in a.iter().enumerate() {
                let at = r.pos;
                match b.get(i) {
                    Some(item) if item != old => patch_item(r, Some(old), item, out, depth + 1)?,
                    item => {
                        r.item(depth + 1)?;
                        if item.is_some() {
                            out.extend_from_slice(&data[at..r.pos]);
                        }
                    }
                }
            }
            for item in b.iter().skip(a.len()) {
                write_item(out, item);
            }
        }
        _ => {
            r.pos = start;
            r.item(depth)?;
            write_item(out, new);
        }
    }
    Ok(())
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.data.len()).ok_or("The descriptor is damaged")?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut a = [0; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    /// A count that must fit in the remaining data, with at least `min` bytes for each entry.
    fn count(&mut self, min: usize) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n.checked_mul(min).is_none_or(|b| b > self.data.len() - self.pos) {
            return Err("The descriptor is damaged".into());
        }
        Ok(n)
    }

    fn unicode(&mut self) -> Result<String, String> {
        let n = self.count(2)?;
        let units: Vec<u16> = self.take(n * 2)?.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
        let s = String::from_utf16_lossy(&units);
        Ok(s.strip_suffix('\0').map(str::to_string).unwrap_or(s))
    }

    fn id(&mut self) -> Result<String, String> {
        let n = self.count(1)?;
        let bytes = self.take(if n == 0 { 4 } else { n })?;
        // Ids are ASCII. Keep other bytes as Latin-1, so that the writer restores them.
        Ok(bytes.iter().map(|&b| b as char).collect())
    }

    fn descriptor(&mut self, depth: u32) -> Result<Descriptor, String> {
        if depth > MAX_DEPTH {
            return Err("The descriptor is nested too deep".into());
        }
        let name = self.unicode()?;
        let class = self.id()?;
        let n = self.count(8)?;
        let mut items = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            let key = self.id()?;
            items.push((key, self.item(depth + 1)?));
        }
        Ok(Descriptor { name, class, items })
    }

    fn item(&mut self, depth: u32) -> Result<Item, String> {
        if depth > MAX_DEPTH {
            return Err("The descriptor is nested too deep".into());
        }
        let kind: [u8; 4] = self.array()?;
        Ok(match &kind {
            b"Objc" | b"GlbO" => Item::Descriptor(self.descriptor(depth + 1)?),
            b"VlLs" => {
                let n = self.count(4)?;
                let mut v = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    v.push(self.item(depth + 1)?);
                }
                Item::List(v)
            }
            b"doub" => Item::Double(self.f64()?),
            b"UntF" => {
                let unit = self.array()?;
                Item::Unit(unit, self.f64()?)
            }
            b"UnFl" => {
                let unit = self.array()?;
                let n = self.count(8)?;
                Item::UnitList(unit, (0..n).map(|_| self.f64()).collect::<Result<_, _>>()?)
            }
            b"TEXT" => Item::Text(self.unicode()?),
            b"enum" => {
                let t = self.id()?;
                Item::Enum(t, self.id()?)
            }
            b"long" => Item::Int(self.u32()? as i32),
            b"comp" => Item::Large(i64::from_be_bytes(self.array()?)),
            b"bool" => Item::Bool(self.take(1)?[0] != 0),
            b"type" | b"GlbC" => {
                let n = self.unicode()?;
                Item::Class(n, self.id()?)
            }
            b"alis" => {
                let n = self.count(1)?;
                Item::Alias(self.take(n)?.to_vec())
            }
            b"tdta" => {
                let n = self.count(1)?;
                Item::Raw(self.take(n)?.to_vec())
            }
            b"ObAr" => {
                let n = self.u32()?;
                Item::ObjectArray(n, self.descriptor(depth + 1)?)
            }
            b"Pth " => {
                let n = self.count(1)?;
                Item::Path(self.take(n)?.to_vec())
            }
            b"obj " => {
                let n = self.count(4)?;
                let mut v = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    v.push(self.reference()?);
                }
                Item::Reference(v)
            }
            k => return Err(format!("Unknown descriptor item type {:?}", String::from_utf8_lossy(k))),
        })
    }

    fn reference(&mut self) -> Result<RefItem, String> {
        let kind: [u8; 4] = self.array()?;
        Ok(match &kind {
            b"prop" => RefItem::Property { name: self.unicode()?, class: self.id()?, key: self.id()? },
            b"Clss" => RefItem::Class { name: self.unicode()?, class: self.id()? },
            b"Enmr" => RefItem::Enum { name: self.unicode()?, class: self.id()?, kind: self.id()?, value: self.id()? },
            b"rele" => RefItem::Offset { name: self.unicode()?, class: self.id()?, offset: self.u32()? },
            b"Idnt" => RefItem::Identifier(self.u32()?),
            b"indx" => RefItem::Index(self.u32()?),
            b"name" => RefItem::Name { name: self.unicode()?, class: self.id()?, value: self.unicode()? },
            k => return Err(format!("Unknown descriptor reference type {:?}", String::from_utf8_lossy(k))),
        })
    }
}

fn unicode(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    out.extend_from_slice(&(units.len() as u32).to_be_bytes());
    for u in units {
        out.extend_from_slice(&u.to_be_bytes());
    }
}

/// Names with 4 characters that are not one of the short 4-character codes.
const LONG_IDS: [&str; 4] = ["warp", "time", "hold", "list"];

fn id(out: &mut Vec<u8>, s: &str) {
    let bytes: Vec<u8> = s.chars().map(|c| c as u32 as u8).collect();
    // A 4-character code has the length 0 in the file.
    let len = if bytes.len() == 4 && !LONG_IDS.contains(&s) { 0 } else { bytes.len() as u32 };
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&bytes);
}

fn write_item(out: &mut Vec<u8>, item: &Item) {
    match item {
        Item::Descriptor(d) => {
            out.extend_from_slice(b"Objc");
            d.write(out);
        }
        Item::List(v) => {
            out.extend_from_slice(b"VlLs");
            out.extend_from_slice(&(v.len() as u32).to_be_bytes());
            for i in v {
                write_item(out, i);
            }
        }
        Item::Double(v) => {
            out.extend_from_slice(b"doub");
            out.extend_from_slice(&v.to_be_bytes());
        }
        Item::Unit(u, v) => {
            out.extend_from_slice(b"UntF");
            out.extend_from_slice(u);
            out.extend_from_slice(&v.to_be_bytes());
        }
        Item::UnitList(u, v) => {
            out.extend_from_slice(b"UnFl");
            out.extend_from_slice(u);
            out.extend_from_slice(&(v.len() as u32).to_be_bytes());
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
        Item::Text(s) => {
            out.extend_from_slice(b"TEXT");
            unicode(out, s);
        }
        Item::Enum(t, v) => {
            out.extend_from_slice(b"enum");
            id(out, t);
            id(out, v);
        }
        Item::Int(v) => {
            out.extend_from_slice(b"long");
            out.extend_from_slice(&v.to_be_bytes());
        }
        Item::Large(v) => {
            out.extend_from_slice(b"comp");
            out.extend_from_slice(&v.to_be_bytes());
        }
        Item::Bool(v) => {
            out.extend_from_slice(b"bool");
            out.push(*v as u8);
        }
        Item::Class(n, c) => {
            out.extend_from_slice(b"type");
            unicode(out, n);
            id(out, c);
        }
        Item::ObjectArray(n, d) => {
            out.extend_from_slice(b"ObAr");
            out.extend_from_slice(&n.to_be_bytes());
            d.write(out);
        }
        Item::Alias(d) | Item::Raw(d) | Item::Path(d) => {
            out.extend_from_slice(match item {
                Item::Alias(_) => b"alis",
                Item::Raw(_) => b"tdta",
                _ => b"Pth ",
            });
            out.extend_from_slice(&(d.len() as u32).to_be_bytes());
            out.extend_from_slice(d);
        }
        Item::Reference(v) => {
            out.extend_from_slice(b"obj ");
            out.extend_from_slice(&(v.len() as u32).to_be_bytes());
            for r in v {
                write_reference(out, r);
            }
        }
    }
}

fn write_reference(out: &mut Vec<u8>, r: &RefItem) {
    let head = |out: &mut Vec<u8>, kind: &[u8; 4], name: &str, class: &str| {
        out.extend_from_slice(kind);
        unicode(out, name);
        id(out, class);
    };
    match r {
        RefItem::Property { name, class, key } => {
            head(out, b"prop", name, class);
            id(out, key);
        }
        RefItem::Class { name, class } => head(out, b"Clss", name, class),
        RefItem::Enum { name, class, kind, value } => {
            head(out, b"Enmr", name, class);
            id(out, kind);
            id(out, value);
        }
        RefItem::Offset { name, class, offset } => {
            head(out, b"rele", name, class);
            out.extend_from_slice(&offset.to_be_bytes());
        }
        RefItem::Identifier(v) => {
            out.extend_from_slice(b"Idnt");
            out.extend_from_slice(&v.to_be_bytes());
        }
        RefItem::Index(v) => {
            out.extend_from_slice(b"indx");
            out.extend_from_slice(&v.to_be_bytes());
        }
        RefItem::Name { name, class, value } => {
            head(out, b"name", name, class);
            unicode(out, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Descriptor {
        Descriptor::new("null")
            .with("Scl ", Item::Unit(*b"#Prc", 100.0))
            .with("masterFXSwitch", Item::Bool(true))
            .with(
                "DrSh",
                Item::Descriptor(
                    Descriptor::new("DrSh")
                        .with("enab", Item::Bool(true))
                        .with("Md  ", Item::Enum("BlnM".into(), "Mltp".into()))
                        .with("Nm  ", Item::Text("Schätten ☂".into()))
                        .with("list", Item::List(vec![Item::Int(-3), Item::Double(0.5), Item::Large(1 << 40)])),
                ),
            )
            .with("raw", Item::Raw(vec![1, 2, 3]))
            .with("pts", Item::UnitList(*b"#Pxl", vec![1.0, 2.0]))
            .with("cls", Item::Class("n".into(), "Lyr ".into()))
            .with("warp", Item::Bool(false))
            .with("path", Item::Path(b"txtu".to_vec()))
            .with(
                "meshPoints",
                Item::ObjectArray(2, Descriptor::new("rationalPoint").with("Hrzn", Item::UnitList(*b"#Pxl", vec![0.0, 9.0]))),
            )
            .with(
                "ref",
                Item::Reference(vec![
                    RefItem::Index(4),
                    RefItem::Identifier(9),
                    RefItem::Name { name: "".into(), class: "Lyr ".into(), value: "Ebene 1".into() },
                    RefItem::Enum { name: "".into(), class: "Lyr ".into(), kind: "Ordn".into(), value: "Trgt".into() },
                ]),
            )
    }

    #[test]
    fn a_descriptor_survives_write_and_parse() {
        let mut bytes = Vec::new();
        sample().write_versioned(&mut bytes);
        let (d, n) = Descriptor::parse_versioned(&bytes).unwrap();
        assert_eq!(n, bytes.len());
        assert_eq!(d, sample());
        assert_eq!(d.number("Scl "), Some(100.0));
        assert_eq!(d.descriptor("DrSh").unwrap().enumeration("Md  "), Some("Mltp"));
        assert_eq!(d.descriptor("DrSh").unwrap().text("Nm  "), Some("Schätten ☂"));
    }

    #[test]
    fn an_id_with_four_characters_has_one_of_two_forms() {
        let mut b = Vec::new();
        Descriptor::new("warp").with("Scl ", Item::Bool(true)).write(&mut b);
        // Name: one unit, a zero. Class: length 4. Key: length 0.
        assert_eq!(b[..14], [0, 0, 0, 1, 0, 0, 0, 0, 0, 4, b'w', b'a', b'r', b'p']);
        assert_eq!(b[14..26], [0, 0, 0, 1, 0, 0, 0, 0, b'S', b'c', b'l', b' ']);
    }

    #[test]
    fn a_patch_changes_only_the_bytes_of_the_changed_items() {
        // The global object, the name without a zero at the end, and the long form of the key
        // `Scl ` are details that the simple form does not keep.
        let mut data = Vec::new();
        data.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 4]);
        data.extend_from_slice(b"null");
        data.extend_from_slice(&3u32.to_be_bytes());
        data.extend_from_slice(b"\0\0\0\x04Scl doub\x3f\xf0\0\0\0\0\0\0");
        data.extend_from_slice(b"\0\0\0\0DrShGlbO");
        let shadow = Descriptor::new("DrSh")
            .with("enab", Item::Bool(true))
            .with("future", Item::Text("x".into()))
            .with("blur", Item::Unit(*b"#Pxl", 5.0));
        shadow.write(&mut data);
        data.extend_from_slice(b"\0\0\0\0listVlLs\0\0\0\x02");
        for v in [1, 2] {
            write_item(&mut data, &Item::Int(v));
        }
        let end = data.len();
        data.extend_from_slice(b"after");

        // The caller knows `DrSh.blur`, `DrSh.Md  ` and the list.
        let known = |blur: f64, list: &[i32]| {
            Descriptor::new("null")
                .with(
                    "DrSh",
                    Item::Descriptor(
                        Descriptor::new("DrSh")
                            .with("blur", Item::Unit(*b"#Pxl", blur))
                            .with("Md  ", Item::Enum("BlnM".into(), "Mltp".into())),
                    ),
                )
                .with("list", Item::List(list.iter().map(|v| Item::Int(*v)).collect()))
        };
        assert_eq!(patch(&data, &known(5.0, &[1, 2]), &known(5.0, &[1, 2])).unwrap(), data[..end]);

        let new = patch(&data, &known(5.0, &[1, 2]), &known(7.0, &[1, 9])).unwrap();
        assert_eq!(new.len(), end);
        let changed: Vec<usize> = (0..end).filter(|&i| new[i] != data[i]).collect();
        // One byte of the number 7.0 and one byte of the integer 9.
        assert_eq!(changed.len(), 2, "{changed:?}");
        let (d, _) = Descriptor::parse(&new).unwrap();
        assert_eq!(d.descriptor("DrSh").unwrap().number("blur"), Some(7.0));
        assert_eq!(d.descriptor("DrSh").unwrap().text("future"), Some("x"));
        assert_eq!(d.list("list").unwrap(), [Item::Int(1), Item::Int(9)]);

        // Lists can become longer and shorter, and keys can disappear.
        for list in [vec![1], vec![], vec![1, 2, 3]] {
            let new = patch(&data, &known(5.0, &[1, 2]), &known(5.0, &list)).unwrap();
            let (d, n) = Descriptor::parse(&new).unwrap();
            assert_eq!((d.list("list").unwrap().len(), n), (list.len(), new.len()));
        }
        let new = patch(&data, &known(5.0, &[1, 2]), &Descriptor::new("null").with("x", Item::Int(1))).unwrap();
        let (d, _) = Descriptor::parse(&new).unwrap();
        assert_eq!(d.items.iter().map(|i| i.0.as_str()).collect::<Vec<_>>(), ["Scl ", "x"]);
        for n in 0..end {
            assert!(patch(&data[..n], &known(5.0, &[1, 2]), &known(7.0, &[2, 2])).is_err());
        }
    }

    #[test]
    fn damaged_descriptors_give_errors() {
        let mut bytes = Vec::new();
        sample().write(&mut bytes);
        for n in 0..bytes.len() {
            assert!(Descriptor::parse(&bytes[..n]).is_err(), "prefix of {n} bytes");
        }
        for i in 0..bytes.len() {
            for bit in [0x01, 0x80, 0xff] {
                let mut b = bytes.clone();
                b[i] ^= bit;
                let _ = Descriptor::parse(&b);
            }
        }
        // Deep nesting must not overflow the stack.
        let mut deep = Descriptor::new("a");
        for _ in 0..1000 {
            deep = Descriptor::new("a").with("x", Item::Descriptor(deep));
        }
        let mut b = Vec::new();
        deep.write(&mut b);
        assert!(Descriptor::parse(&b).is_err());
    }
}
