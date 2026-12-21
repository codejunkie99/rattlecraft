//! Photoshop action descriptors: the structured data in PSD layer blocks and in the preset
//! files `.asl`, `.grd` (version 5) and `.abr` (version 6 and later).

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

fn id(out: &mut Vec<u8>, s: &str) {
    let bytes: Vec<u8> = s.chars().map(|c| c as u32 as u8).collect();
    // A key of 4 characters has the length 0 in the file.
    let len = if bytes.len() == 4 { 0 } else { bytes.len() as u32 };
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
        Item::Alias(d) | Item::Raw(d) => {
            out.extend_from_slice(if matches!(item, Item::Alias(_)) { b"alis" } else { b"tdta" });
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
