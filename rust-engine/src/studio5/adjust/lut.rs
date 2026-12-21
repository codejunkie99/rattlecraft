//! Color lookup tables: 1D and 3D tables from `.cube`, `.3dl` and `.look` files, and the
//! interpolation between the entries.

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};

use super::tone::lerp3;

pub const MAX_SIZE_1D: usize = 65_536;
pub const MAX_SIZE_3D: usize = 256;
/// File extensions that [`parse`] reads.
pub const EXTENSIONS: &[&str] = &["cube", "3dl", "look"];

/// Output values at equal steps of the input. The range of the input is `min` to `max` for each
/// channel, and an input outside the range uses the first or the last entry.
#[derive(Clone, PartialEq)]
pub struct Table {
    /// Entries for each channel. A 1D table has `size` entries. A 3D table has `size`³ entries,
    /// and the red index changes fastest.
    pub size: usize,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub data: Vec<[f32; 3]>,
}

/// A color lookup table. A file can contain a 1D table, a 3D table, or both. With both, the
/// color goes through the 1D table first.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(try_from = "LutJson", into = "LutJson")]
pub struct Lut {
    pub title: String,
    pub curve: Option<Table>,
    pub cube: Option<Table>,
}

impl std::fmt::Debug for Lut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size = |t: &Option<Table>| t.as_ref().map(|t| t.size);
        write!(f, "Lut({:?}, 1D {:?}, 3D {:?})", self.title, size(&self.curve), size(&self.cube))
    }
}

impl Table {
    fn count(size: usize, cube: bool) -> usize {
        if cube { size * size * size } else { size }
    }

    fn check(&self, cube: bool) -> Result<(), String> {
        let max = if cube { MAX_SIZE_3D } else { MAX_SIZE_1D };
        if !(2..=max).contains(&self.size) {
            return Err(format!("The size of the table must be between 2 and {max}, not {}", self.size));
        }
        if (0..3).any(|c| !(self.min[c].is_finite() && self.max[c].is_finite() && self.min[c] < self.max[c])) {
            return Err("The input range of the table is not valid".into());
        }
        let want = Self::count(self.size, cube);
        if self.data.len() != want {
            return Err(format!("The table has {} entries, but its size needs {want}", self.data.len()));
        }
        if self.data.iter().flatten().any(|v| !v.is_finite()) {
            return Err("The table contains a value that is not a number".into());
        }
        Ok(())
    }

    /// The position in the table: 0 to `size` - 1.
    #[inline(always)]
    fn position(&self, v: f32, c: usize) -> f32 {
        let last = (self.size - 1) as f32;
        ((v - self.min[c]) / (self.max[c] - self.min[c]) * last).max(0.0).min(last)
    }

    #[inline(always)]
    fn eval_curve(&self, c: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|ch| {
            let p = self.position(c[ch], ch);
            let i = (p as usize).min(self.size - 2);
            let (a, b) = (self.data[i][ch], self.data[i + 1][ch]);
            a + (b - a) * (p - i as f32)
        })
    }

    /// Tetrahedral interpolation: it divides the cell into six tetrahedra. Neutral colors stay
    /// on the diagonal of the cell, so a table with a neutral gray axis keeps grays neutral.
    #[inline(always)]
    fn eval_cube(&self, c: [f32; 3]) -> [f32; 3] {
        let n = self.size;
        let p = [self.position(c[0], 0), self.position(c[1], 1), self.position(c[2], 2)];
        let i = [(p[0] as usize).min(n - 2), (p[1] as usize).min(n - 2), (p[2] as usize).min(n - 2)];
        let [r, g, b] = [p[0] - i[0] as f32, p[1] - i[1] as f32, p[2] - i[2] as f32];
        let (dr, dg, db) = (1, n, n * n);
        let at = i[0] + i[1] * dg + i[2] * db;
        // The two corners between the first and the last corner of the tetrahedron, and the
        // three fractions in descending order.
        let (one, two, hi, mid, lo) = if r > g {
            if g > b {
                (dr, dr + dg, r, g, b)
            } else if r > b {
                (dr, dr + db, r, b, g)
            } else {
                (db, dr + db, b, r, g)
            }
        } else if b > g {
            (db, dg + db, b, g, r)
        } else if b > r {
            (dg, dg + db, g, b, r)
        } else {
            (dg, dr + dg, g, r, b)
        };
        let cell = &self.data[at..=at + dr + dg + db];
        let (c0, c1, c2, c3) = (&cell[0], &cell[one], &cell[two], &cell[dr + dg + db]);
        let (w0, w1, w2) = (1.0 - hi, hi - mid, mid - lo);
        [
            w0 * c0[0] + w1 * c1[0] + w2 * c2[0] + lo * c3[0],
            w0 * c0[1] + w1 * c1[1] + w2 * c2[1] + lo * c3[1],
            w0 * c0[2] + w1 * c1[2] + w2 * c2[2] + lo * c3[2],
        ]
    }
}

impl Lut {
    /// Makes a 3D table from a function of the encoded color.
    pub fn from_fn(title: impl Into<String>, size: usize, f: impl Fn([f32; 3]) -> [f32; 3]) -> Self {
        let size = size.clamp(2, MAX_SIZE_3D);
        let v = |i: usize| i as f32 / (size - 1) as f32;
        let data = (0..size * size * size).map(|i| f([v(i % size), v(i / size % size), v(i / (size * size))])).collect();
        Self { title: title.into(), curve: None, cube: Some(Table { size, min: [0.0; 3], max: [1.0; 3], data }) }
    }

    /// Gives an error for a table that [`Lut::eval`] cannot use.
    pub fn validate(&self) -> Result<(), String> {
        if self.curve.is_none() && self.cube.is_none() {
            return Err("The lookup table is empty".into());
        }
        self.curve.as_ref().map_or(Ok(()), |t| t.check(false))?;
        self.cube.as_ref().map_or(Ok(()), |t| t.check(true))
    }

    /// The output color. The table must be valid.
    #[inline(always)]
    pub fn eval(&self, mut c: [f32; 3]) -> [f32; 3] {
        if let Some(t) = &self.curve {
            c = t.eval_curve(c);
        }
        match &self.cube {
            Some(t) => t.eval_cube(c),
            None => c,
        }
    }

    /// The largest input value that all channels of the table contain. Values above it need the
    /// extension for high dynamic range.
    pub fn top(&self) -> f32 {
        let t = self.curve.as_ref().or(self.cube.as_ref());
        t.map_or(1.0, |t| t.max[0].min(t.max[1]).min(t.max[2])).max(1e-3)
    }

    /// Mixes the table with the identity. 0 gives the identity and 1 gives this table.
    pub fn mixed(&self, amount: f32) -> Lut {
        Lut::from_fn(self.title.clone(), 33, |c| lerp3(c, self.eval(c), amount))
    }

    /// The text of a `.cube` file.
    pub fn to_cube(&self) -> String {
        let mut s = String::new();
        // The format has no escape character, so the title must not contain a quotation mark.
        let title: String = self.title.chars().map(|c| if c == '"' || c.is_control() { ' ' } else { c }).collect();
        let _ = writeln!(s, "TITLE \"{title}\"");
        let both = self.curve.is_some() && self.cube.is_some();
        for (t, dim) in [(&self.curve, "1D"), (&self.cube, "3D")] {
            let Some(t) = t else { continue };
            let _ = writeln!(s, "LUT_{dim}_SIZE {}", t.size);
            if both {
                let _ = writeln!(s, "LUT_{dim}_INPUT_RANGE {} {}", t.min[0], t.max[0]);
            } else if t.min != [0.0; 3] || t.max != [1.0; 3] {
                let _ = writeln!(s, "DOMAIN_MIN {} {} {}", t.min[0], t.min[1], t.min[2]);
                let _ = writeln!(s, "DOMAIN_MAX {} {} {}", t.max[0], t.max[1], t.max[2]);
            }
        }
        for t in [&self.curve, &self.cube].into_iter().flatten() {
            for [r, g, b] in &t.data {
                let _ = writeln!(s, "{r:.6} {g:.6} {b:.6}");
            }
        }
        s
    }
}

/// Reads a lookup table. The extension of `name` selects the format. Without a known extension,
/// the content selects it.
pub fn parse(name: &str, bytes: &[u8]) -> Result<Lut, String> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let stem = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let (stem, ext) = stem.rsplit_once('.').unwrap_or((stem, ""));
    let mut lut = match ext.to_ascii_lowercase().as_str() {
        "cube" => parse_cube(text),
        "3dl" => parse_3dl(text),
        "look" => parse_look(text),
        _ if text.trim_start().starts_with('<') => parse_look(text),
        _ if text.contains("LUT_3D_SIZE") || text.contains("LUT_1D_SIZE") => parse_cube(text),
        _ => parse_3dl(text),
    }?;
    if lut.title.is_empty() {
        lut.title = stem.to_string();
    }
    Ok(lut)
}

/// The three numbers of one table line.
fn entry(line: &str, number: usize) -> Result<[f32; 3], String> {
    let mut out = [0.0; 3];
    let mut words = line.split_whitespace();
    for v in &mut out {
        let word = words.next().ok_or_else(|| format!("Line {number}: a table line must have three numbers"))?;
        *v = word.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("Line {number}: {} is not a number", quoted(word)))?;
    }
    if words.next().is_some() {
        return Err(format!("Line {number}: a table line must have three numbers"));
    }
    Ok(out)
}

/// A short part of a text from a file, for an error message.
fn quoted(s: &str) -> String {
    let short: String = s.chars().take(24).filter(|c| !c.is_control()).collect();
    format!("\"{short}\"")
}

/// Reads the text of a `.cube` file (Adobe and DaVinci Resolve).
pub fn parse_cube(text: &str) -> Result<Lut, String> {
    let (mut title, mut size1, mut size3) = (String::new(), None, None);
    let (mut min, mut max) = ([0.0f32; 3], [1.0f32; 3]);
    let (mut range1, mut range3) = (None, None);
    let mut data: Vec<[f32; 3]> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let (n, line) = (i + 1, raw.trim());
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let word = line.split_whitespace().next().unwrap_or("");
        if word.parse::<f32>().is_ok() {
            data.push(entry(line.split('#').next().unwrap_or(""), n)?);
            continue;
        }
        if !data.is_empty() {
            return Err(format!("Line {n}: {} is not a table line", quoted(word)));
        }
        let rest = line[word.len()..].trim();
        if word == "TITLE" {
            // The title can contain a number sign, so the comment rule does not apply to it.
            title = match (rest.find('"'), rest.rfind('"')) {
                (Some(a), Some(b)) if b > a => rest[a + 1..b].to_string(),
                _ => rest.trim_matches('"').to_string(),
            };
            continue;
        }
        let rest = rest.split('#').next().unwrap_or("").trim();
        let size = |max: usize| {
            let v = rest.parse::<usize>().ok().filter(|v| (2..=max).contains(v));
            v.ok_or_else(|| format!("Line {n}: {word} must be a whole number between 2 and {max}"))
        };
        let range = || {
            let v: Vec<f32> = rest.split_whitespace().filter_map(|w| w.parse().ok()).collect();
            if v.len() == 2 && v[0].is_finite() && v[1].is_finite() && v[0] < v[1] {
                Ok(([v[0]; 3], [v[1]; 3]))
            } else {
                Err(format!("Line {n}: {word} must have two numbers in ascending order"))
            }
        };
        match word {
            "LUT_1D_SIZE" => size1 = Some(size(MAX_SIZE_1D)?),
            "LUT_3D_SIZE" => size3 = Some(size(MAX_SIZE_3D)?),
            "DOMAIN_MIN" => min = entry(rest, n)?,
            "DOMAIN_MAX" => max = entry(rest, n)?,
            "LUT_1D_INPUT_RANGE" => range1 = Some(range()?),
            "LUT_3D_INPUT_RANGE" => range3 = Some(range()?),
            // Programs add their own keywords, for example LUT_IN_VIDEO_RANGE. They all use
            // capital letters. Other text shows that this is not a .cube file.
            _ if word.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') => {}
            _ => return Err(format!("Line {n}: {} is not a keyword of a .cube file", quoted(word))),
        }
    }
    let n1 = size1.unwrap_or(0);
    let n3 = size3.map_or(0, |n| Table::count(n, true));
    if n1 + n3 == 0 {
        return Err("The file has no LUT_1D_SIZE and no LUT_3D_SIZE".into());
    }
    if data.len() != n1 + n3 {
        return Err(format!("The file has {} table lines, but its size needs {}", data.len(), n1 + n3));
    }
    let cube_data = data.split_off(n1);
    let table = |size: Option<usize>, range: Option<([f32; 3], [f32; 3])>, data| {
        let (min, max) = range.unwrap_or((min, max));
        size.map(|size| Table { size, min, max, data })
    };
    let lut = Lut { title, curve: table(size1, range1, data), cube: table(size3, range3, cube_data) };
    lut.validate()?;
    Ok(lut)
}

/// Reads the text of a `.3dl` file (Autodesk Lustre and Flame). The numbers are whole numbers,
/// and the blue index changes fastest.
pub fn parse_3dl(text: &str) -> Result<Lut, String> {
    let mut mesh: Vec<f32> = Vec::new();
    let mut declared: Option<(u32, u32)> = None;
    let mut data: Vec<[f32; 3]> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let (n, line) = (i + 1, raw.split('#').next().unwrap_or("").trim());
        let Some(word) = line.split_whitespace().next() else { continue };
        if word.parse::<f32>().is_err() {
            if word.eq_ignore_ascii_case("mesh") {
                let v: Vec<u32> = line.split_whitespace().skip(1).filter_map(|w| w.parse().ok()).collect();
                match v[..] {
                    [a, b] if (1..=8).contains(&a) && (8..=16).contains(&b) => declared = Some((a, b)),
                    _ => return Err(format!("Line {n}: Mesh must have two numbers, for example \"Mesh 4 12\"")),
                }
            } else if !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(format!("Line {n}: {} is not a number", quoted(word)));
            }
            // Other words are 3DMESH at the start, and LUT8 and gamma at the end.
            continue;
        }
        if data.is_empty() && mesh.is_empty() && line.split_whitespace().count() > 3 {
            for w in line.split_whitespace() {
                let v = w.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0);
                mesh.push(v.ok_or_else(|| format!("Line {n}: {} is not a mesh value", quoted(w)))?);
            }
            if mesh.len() > MAX_SIZE_3D || mesh.windows(2).any(|w| w[1] <= w[0]) {
                return Err(format!("Line {n}: the mesh values must be in ascending order"));
            }
            continue;
        }
        data.push(entry(line, n)?);
    }
    // Without a mesh line, the number of table lines gives the size.
    let size = match (mesh.len(), declared) {
        (0, Some((a, _))) => (1usize << a) + 1,
        (0, None) => (2..=MAX_SIZE_3D).find(|&n| Table::count(n, true) >= data.len()).unwrap_or(MAX_SIZE_3D),
        (n, _) => n,
    };
    let want = Table::count(size, true);
    if data.len() != want {
        return Err(format!("The file has {} table lines, but its size needs {want}", data.len()));
    }
    let highest = data.iter().flatten().fold(0.0f32, |m, &v| m.max(v));
    // The file does not always name its output depth. Files use 8, 10, 12, 14 or 16 bits, and
    // some programs write one more than the largest code.
    let bits = declared.map_or_else(|| (8..=16).step_by(2).find(|&b| highest <= (1u32 << b) as f32).unwrap_or(16), |(_, b)| b);
    let scale = 1.0 / ((1u32 << bits) - 1) as f32;
    let mut out = vec![[0.0; 3]; want];
    for (i, v) in data.iter().enumerate() {
        let (r, g, b) = (i / (size * size), i / size % size, i % size);
        out[r + size * (g + size * b)] = v.map(|v| v * scale);
    }
    let lut = Lut { title: String::new(), curve: mesh_curve(&mesh), cube: Some(Table { size, min: [0.0; 3], max: [1.0; 3], data: out }) };
    lut.validate()?;
    Ok(lut)
}

/// The mesh line gives the input value of each entry. Most files have equal steps and need no
/// curve. For other files, the result is a curve from the input to the position in the table.
fn mesh_curve(mesh: &[f32]) -> Option<Table> {
    let (parts, top) = (mesh.len().checked_sub(1).filter(|&n| n > 0)? as f32, mesh.last().copied()?);
    // The last value is 1023 or 1024 for steps of 64, so a difference of one code is normal.
    if mesh.iter().enumerate().all(|(i, &v)| (v - top * i as f32 / parts).abs() <= 1.01) {
        return None;
    }
    let size = 4097;
    let data = (0..size)
        .map(|i| {
            let v = top * i as f32 / (size - 1) as f32;
            let k = mesh.partition_point(|&m| m <= v).clamp(1, mesh.len() - 1);
            let t = ((v - mesh[k - 1]) / (mesh[k] - mesh[k - 1])).clamp(0.0, 1.0);
            [((k - 1) as f32 + t) / parts; 3]
        })
        .collect();
    Some(Table { size, min: [0.0; 3], max: [1.0; 3], data })
}

/// Reads the text of a `.look` file (IRIDAS). It is XML with the table as hexadecimal numbers.
pub fn parse_look(text: &str) -> Result<Lut, String> {
    // Comments can contain element names, so remove them first.
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<!--") {
        clean.push_str(before);
        rest = after.split_once("-->").map_or("", |(_, r)| r);
    }
    clean.push_str(rest);
    if !clean.contains("<look") {
        return Err("The file has no <look> element".into());
    }
    if element(&clean, "mask").is_some() {
        return Err("This .look file has a mask. A lookup table cannot contain a mask.".into());
    }
    let table = element(&clean, "LUT").ok_or("The .look file has no <LUT> element. Files with only grading steps are not supported.")?;
    let value = |name: &str| element(table, name).map(|s| s.replace(['"', '\''], "")).ok_or_else(|| format!("The <LUT> element has no <{name}>"));
    let size = value("size")?.trim().parse::<usize>().ok().filter(|n| (2..=MAX_SIZE_3D).contains(n));
    let size = size.ok_or_else(|| format!("The size of the table must be between 2 and {MAX_SIZE_3D}"))?;
    let hex: Vec<u8> = value("data")?.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let want = Table::count(size, true);
    if hex.len() != want * 24 {
        return Err(format!("The table has {} hexadecimal digits, but its size needs {}", hex.len(), want * 24));
    }
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.chunks_exact(2) {
        match (digit(pair[0]), digit(pair[1])) {
            (Some(a), Some(b)) => bytes.push(a << 4 | b),
            _ => return Err("The table contains a character that is not a hexadecimal digit".into()),
        }
    }
    let title = element(&clean, "title").map(|s| s.replace('"', "").trim().to_string()).unwrap_or_default();
    let lut = Lut { title, curve: None, cube: Some(Table { size, min: [0.0; 3], max: [1.0; 3], data: triples(&bytes) }) };
    lut.validate()?;
    Ok(lut)
}

/// The text between the start tag and the end tag of the first element with this name.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let mut from = 0;
    loop {
        let start = from + xml[from..].find(&open)? + open.len();
        let tail = &xml[start..];
        // A longer name, for example <LUTs>, is another element.
        if tail.starts_with(|c: char| c == '>' || c.is_whitespace()) {
            let body = &tail[tail.find('>')? + 1..];
            return Some(&body[..body.find(&format!("</{name}>"))?]);
        }
        from = start;
    }
}

fn triples(bytes: &[u8]) -> Vec<[f32; 3]> {
    let f = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    bytes.chunks_exact(12).map(|b| [f(b), f(&b[4..]), f(&b[8..])]).collect()
}

// --- JSON form -----------------------------------------------------------------------------

/// A table in JSON. The data is compressed and in base64, because a list of numbers would need
/// ten times the space.
#[derive(Serialize, Deserialize)]
struct TableJson {
    size: usize,
    #[serde(default)]
    min: [f32; 3],
    #[serde(default = "ones")]
    max: [f32; 3],
    data: String,
}

fn ones() -> [f32; 3] {
    [1.0; 3]
}

#[derive(Serialize, Deserialize)]
struct LutJson {
    #[serde(default)]
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    curve: Option<TableJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cube: Option<TableJson>,
}

impl From<Lut> for LutJson {
    fn from(l: Lut) -> Self {
        let table = |t: Table| {
            let raw: Vec<u8> = t.data.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
            let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
            // A write to memory does not fail.
            let packed = z.write_all(&raw).and_then(|()| z.finish()).unwrap_or_default();
            TableJson { size: t.size, min: t.min, max: t.max, data: to_base64(&packed) }
        };
        Self { title: l.title, curve: l.curve.map(table), cube: l.cube.map(table) }
    }
}

impl TryFrom<LutJson> for Lut {
    type Error = String;

    fn try_from(j: LutJson) -> Result<Self, String> {
        let table = |t: Option<TableJson>, cube: bool| {
            let Some(t) = t else { return Ok(None) };
            let max = if cube { MAX_SIZE_3D } else { MAX_SIZE_1D };
            if !(2..=max).contains(&t.size) {
                return Err(format!("The size of the table must be between 2 and {max}, not {}", t.size));
            }
            let want = Table::count(t.size, cube) as u64 * 12;
            let packed = from_base64(&t.data).ok_or("The data of the lookup table is not valid base64")?;
            let mut raw = Vec::new();
            // The limit stops a small damaged block that would expand to a very large one.
            let read = ZlibDecoder::new(&packed[..]).take(want + 1).read_to_end(&mut raw);
            if read.is_err() || raw.len() as u64 != want {
                return Err("The data of the lookup table is damaged".to_string());
            }
            Ok(Some(Table { size: t.size, min: t.min, max: t.max, data: triples(&raw) }))
        };
        let lut = Lut { title: j.title, curve: table(j.curve, false)?, cube: table(j.cube, true)? };
        lut.validate()?;
        Ok(lut)
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn to_base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { BASE64[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

fn from_base64(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 2);
    for c in s.chunks(4) {
        let mut n = 0;
        for i in 0..4 {
            let v = match c.get(i) {
                Some(b) => BASE64.iter().position(|x| x == b)? as u32,
                None => 0,
            };
            n = n << 6 | v;
        }
        if c.len() == 1 {
            return None;
        }
        out.extend_from_slice(&n.to_be_bytes()[1..c.len()]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3], e: f32) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() <= e)
    }

    const INVERT: &str = "# comment\n\nTITLE \"Invert #1\"\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 1 1\n\
        1 1 1\n0 1 1 # red\n1 0 1\n0 0 1\n1 1 0\n0 1 0\n1 0 0\n0 0 0\n# end\n";

    #[test]
    fn a_cube_file_with_comments_has_the_calculated_values() {
        let l = parse("invert.cube", INVERT.as_bytes()).unwrap();
        assert_eq!(l.title, "Invert #1");
        for c in [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.2, 0.5, 0.9], [0.9, 0.9, 0.1], [0.3, 0.3, 0.3], [1.0, 1.0, 1.0]] {
            assert!(close(l.eval(c), c.map(|v| 1.0 - v), 1e-6), "{c:?} {:?}", l.eval(c));
        }
        // Windows line ends, a byte order mark and an unknown keyword.
        let other = format!("\u{feff}{}", INVERT.replace("LUT_3D_SIZE", "LUT_IN_VIDEO_RANGE 1\nLUT_3D_SIZE").replace('\n', "\r\n"));
        assert_eq!(parse("x.CUBE", other.as_bytes()).unwrap(), l);
        assert_eq!(parse("without extension", INVERT.as_bytes()).unwrap(), l);
    }

    #[test]
    fn tetrahedral_interpolation_uses_four_corners() {
        // Only the corner (1, 1, 1) is white. Tetrahedral interpolation gives the smallest
        // channel, and trilinear interpolation would give the product.
        let l = Lut::from_fn("", 2, |c| if c == [1.0; 3] { [1.0; 3] } else { [0.0; 3] });
        for c in [[0.5, 0.6, 0.7], [0.7, 0.6, 0.5], [0.6, 0.5, 0.7], [0.5, 0.7, 0.6], [0.7, 0.5, 0.6], [0.6, 0.7, 0.5]] {
            assert!(close(l.eval(c), [0.5; 3], 1e-6), "{c:?} {:?}", l.eval(c));
        }
        // All corners take part: a table of a function that is linear gives this function.
        let f = |[r, g, b]: [f32; 3]| [0.3 * r + 0.2 * g + 0.1 * b, 0.9 - 0.5 * g, 0.5 * r + 0.5 * b];
        let l = Lut::from_fn("", 5, f);
        for i in 0..1000 {
            let c = [(i * 7 % 101) as f32 / 100.0, (i * 13 % 101) as f32 / 100.0, (i * 29 % 101) as f32 / 100.0];
            assert!(close(l.eval(c), f(c), 1e-5), "{c:?}");
        }
        assert!(close(l.eval([f32::NAN, 9.0, f32::NEG_INFINITY]), f([0.0, 1.0, 0.0]), 1e-6), "values outside the table");
    }

    #[test]
    fn one_dimensional_tables_and_combined_files() {
        let l = parse_cube("LUT_1D_SIZE 3\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\n0 1 0\n0.5 0.5 0.25\n1 0 1\n").unwrap();
        assert!(close(l.eval([1.0, 1.0, 1.0]), [0.5, 0.5, 0.25], 1e-6));
        assert!(close(l.eval([0.5, 1.5, 3.0]), [0.25, 0.25, 1.0], 1e-6));
        assert_eq!(l.top(), 2.0);
        // DaVinci Resolve: the 1D table is first and the input ranges have their own keywords.
        let mut both = String::from("LUT_1D_SIZE 2\nLUT_1D_INPUT_RANGE 0.0 4.0\nLUT_3D_SIZE 2\nLUT_3D_INPUT_RANGE 0 1\n0 0 0\n1 1 1\n");
        both.push_str(&INVERT.lines().filter(|l| l.starts_with(['0', '1'])).collect::<Vec<_>>().join("\n"));
        let l = parse_cube(&both).unwrap();
        assert!(close(l.eval([1.0, 2.0, 4.0]), [0.75, 0.5, 0.0], 1e-6), "{:?}", l.eval([1.0, 2.0, 4.0]));
        assert_eq!(parse_cube(&l.to_cube()).unwrap(), l);
    }

    #[test]
    fn a_written_cube_file_gives_the_same_table() {
        let mut l = Lut::from_fn("Quote \" and é", 9, |[r, g, b]| [r * r, g.sqrt() * 1.2, b - 0.1]);
        let back = parse_cube(&l.to_cube()).unwrap();
        assert_eq!(back.title, "Quote   and é");
        let (a, b) = (l.cube.as_ref().unwrap(), back.cube.as_ref().unwrap());
        assert!(a.data.iter().zip(&b.data).all(|(x, y)| close(*x, *y, 1e-6)));
        l.cube.as_mut().unwrap().max = [2.0, 3.0, 4.0];
        assert_eq!(parse_cube(&l.to_cube()).unwrap().cube.unwrap().max, [2.0, 3.0, 4.0]);
    }

    #[test]
    fn damaged_cube_files_give_an_error() {
        let bad = |t: &str, want: &str| {
            let e = parse_cube(t).unwrap_err();
            assert!(e.contains(want), "{e}");
        };
        bad("", "no LUT_1D_SIZE");
        bad("LUT_3D_SIZE 1\n", "between 2 and 256");
        bad("LUT_3D_SIZE 999999999999999999999\n", "between 2 and 256");
        bad("LUT_3D_SIZE -2\n", "between 2 and 256");
        bad(&INVERT.replace("SIZE 2", "SIZE 3"), "8 table lines, but its size needs 27");
        bad(&INVERT.replace("0 1 0\n", "0 1\n"), "Line 12");
        bad(&INVERT.replace("0 1 0\n", "0 1 0 5\n"), "three numbers");
        bad(&INVERT.replace("0 1 0\n", "0 nan 0\n"), "\"nan\"");
        bad(&INVERT.replace("0 1 0\n", "0 1e99 0\n"), "\"1e99\"");
        bad(&INVERT.replace("DOMAIN_MAX 1", "DOMAIN_MAX 0"), "input range");
        bad(&INVERT.replace("1 0 0\n", "TITLE \"late\"\n1 0 0\n"), "not a table line");
        bad("hello world\n", "not a keyword");
        // No prefix of a file is a complete table, and no damaged byte stops the program.
        let end = INVERT.find("\n# end").unwrap();
        for i in 0..end - 1 {
            assert!(parse("x.cube", &INVERT.as_bytes()[..i]).is_err(), "prefix {i}");
        }
        for i in 0..INVERT.len() {
            let mut b = INVERT.as_bytes().to_vec();
            b[i] ^= 0x91;
            let _ = parse("x.cube", &b);
            let _ = parse("x.3dl", &b);
            let _ = parse("x.look", &b);
        }
    }

    /// A `.3dl` text with the table of a function. The mesh is the first line.
    fn write_3dl(mesh: &[u32], top: u32, f: impl Fn([f32; 3]) -> [f32; 3]) -> String {
        let n = mesh.len();
        let last = mesh[n - 1] as f32;
        let mut s = mesh.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(" ") + "\n";
        for i in 0..n * n * n {
            let c = f([i / (n * n), i / n % n, i % n].map(|k| mesh[k] as f32 / last));
            let _ = writeln!(s, "{} {} {}", (c[0] * top as f32).round(), (c[1] * top as f32).round(), (c[2] * top as f32).round());
        }
        s
    }

    #[test]
    fn a_3dl_file_has_blue_first_and_whole_numbers() {
        let mesh: Vec<u32> = (0..17).map(|i| (i * 64).min(1023)).collect();
        let f = |[r, g, b]: [f32; 3]| [r, g * 0.5, 1.0 - b];
        for top in [1023, 4095, 65535] {
            let text = format!("# Lustre\n3DMESH\n{}LUT8\ngamma 1.0\n", write_3dl(&mesh, top, f));
            let l = parse("a.3dl", text.as_bytes()).unwrap();
            assert!(l.curve.is_none() && l.cube.as_ref().unwrap().size == 17 && l.title == "a");
            for c in [[0.0, 0.0, 0.0], [1.0, 0.0, 0.5], [0.3, 0.9, 0.1]] {
                assert!(close(l.eval(c), f(c), 2e-3), "{top} {c:?} {:?}", l.eval(c));
            }
        }
        // "Mesh" gives the output depth. Without it, a dark table would look brighter.
        let dark = write_3dl(&mesh, 200, |c| c);
        let l = parse_3dl(&format!("Mesh 4 12\n{dark}")).unwrap();
        assert!(close(l.eval([1.0; 3]), [200.0 / 4095.0; 3], 1e-5));
        // Without a mesh line, the number of lines gives the size.
        let lines = write_3dl(&mesh, 4095, f).split_once('\n').unwrap().1.to_string();
        assert_eq!(parse_3dl(&lines).unwrap().cube.unwrap().size, 17);
    }

    #[test]
    fn a_3dl_mesh_with_unequal_steps_keeps_the_input_positions() {
        let mesh = [0, 10, 40, 160, 640, 1023];
        let l = parse_3dl(&write_3dl(&mesh, 65535, |c| c)).unwrap();
        for v in [0.0, 0.005, 0.03, 0.2, 0.55, 0.9, 1.0] {
            assert!(close(l.eval([v; 3]), [v; 3], 1e-3), "{v} {:?}", l.eval([v; 3]));
        }
        assert!(parse_3dl("0 10 5 20\n0 0 0\n").is_err());
        assert!(parse_3dl("0 64 128 1023\n0 0 0\n").is_err());
        assert!(parse_3dl("Mesh 40 12\n").is_err());
        assert!(parse_3dl("").is_err());
    }

    fn write_look(size: usize, f: impl Fn([f32; 3]) -> [f32; 3]) -> String {
        let l = Lut::from_fn("", size, f);
        let mut hex = String::new();
        for (i, v) in l.cube.unwrap().data.iter().flatten().enumerate() {
            for b in v.to_le_bytes() {
                let _ = write!(hex, "{b:02X}");
            }
            if i % 8 == 7 {
                hex.push_str("\n      ");
            }
        }
        format!(
            "<?xml version=\"1.0\" ?>\n<look>\n  <!-- <LUT>none</LUT> -->\n  <shaders/>\n  <LUT>\n    <size>\"{size}\"</size>\n    <data>\"\n      {hex}\"\n    </data>\n  </LUT>\n</look>\n"
        )
    }

    #[test]
    fn a_look_file_has_hexadecimal_numbers() {
        let f = |[r, g, b]: [f32; 3]| [r * 0.5, b, g];
        let text = write_look(4, f);
        let l = parse("film.look", text.as_bytes()).unwrap();
        assert_eq!(l.title, "film");
        assert!(close(l.eval([1.0, 0.2, 0.7]), [0.5, 0.7, 0.2], 1e-6));
        let bad = |t: String| parse_look(&t).unwrap_err();
        assert!(bad(text.replace("\"4\"", "\"5\"")).contains("needs 3000"));
        assert!(bad(text.replace("<LUT>", "<LUX>")).contains("no <LUT>"));
        assert!(bad(text.replace("<shaders/>", "<mask>1</mask>")).contains("mask"));
        assert!(bad(text.replacen("0000", "00G0", 1)).contains("hexadecimal"));
        // The number 0000C07F is NaN.
        assert!(bad(text.replacen("00000000", "0000C07F", 1)).contains("not a number"));
        let end = text.find("</LUT>").unwrap();
        for i in (0..end).step_by(7) {
            assert!(parse_look(&text[..i]).is_err());
        }
    }

    #[test]
    fn the_json_form_keeps_the_exact_table() {
        let mut l = Lut::from_fn("Ü", 7, |[r, g, b]| [r.sin(), g * 1.7, -b]);
        l.curve = Some(Table { size: 3, min: [-1.0, 0.0, 0.0], max: [1.0, 2.0, 3.0], data: vec![[0.0; 3], [0.1; 3], [1.0; 3]] });
        let text = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<Lut>(&text).unwrap(), l);
        let mut v = serde_json::to_value(&l).unwrap();
        v["cube"]["size"] = 8.into();
        assert!(serde_json::from_value::<Lut>(v.clone()).is_err());
        v["cube"]["size"] = 7.into();
        for bad in ["", "????", "AAAA", "A"] {
            v["cube"]["data"] = bad.into();
            assert!(serde_json::from_value::<Lut>(v.clone()).is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<Lut>("{}").is_err());
    }

    #[test]
    fn base64_agrees_with_the_standard() {
        for (raw, text) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(to_base64(raw.as_bytes()), text);
            assert_eq!(from_base64(text).unwrap(), raw.as_bytes());
        }
        assert_eq!(from_base64("Z"), None);
        assert_eq!(from_base64("é"), None);
    }
}
