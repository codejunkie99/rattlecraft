//! Bytes of a file: shared slices, a reader with checked lengths, and big-endian output.

use std::fmt;
use std::ops::{Deref, Range};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A part of a shared buffer. A clone copies no data, so the parts of a file that did not
/// change can go into a new file and into undo steps without cost.
#[derive(Clone, Default)]
pub struct Blob {
    buf: Option<Arc<Vec<u8>>>,
    start: usize,
    len: usize,
}

impl Blob {
    pub fn new(data: Vec<u8>) -> Self {
        let len = data.len();
        if len == 0 { Self::default() } else { Self { buf: Some(Arc::new(data)), start: 0, len } }
    }

    pub fn shared(buf: Arc<Vec<u8>>) -> Self {
        let len = buf.len();
        Self { buf: Some(buf), start: 0, len }
    }

    /// The bytes `range` of this blob. The caller makes sure that the range is inside.
    pub fn slice(&self, range: Range<usize>) -> Blob {
        assert!(range.start <= range.end && range.end <= self.len, "the range is outside of the blob");
        Self { buf: self.buf.clone(), start: self.start + range.start, len: range.end - range.start }
    }

    pub fn from_offset(&self, start: usize) -> Blob {
        self.slice(start.min(self.len)..self.len)
    }
}

impl Deref for Blob {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.buf {
            Some(b) => &b[self.start..self.start + self.len],
            None => &[],
        }
    }
}

impl From<Vec<u8>> for Blob {
    fn from(v: Vec<u8>) -> Self {
        Self::new(v)
    }
}

impl From<&[u8]> for Blob {
    fn from(v: &[u8]) -> Self {
        Self::new(v.to_vec())
    }
}

impl PartialEq for Blob {
    fn eq(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (&self.buf, &other.buf)
            && Arc::ptr_eq(a, b)
            && self.start == other.start
            && self.len == other.len
        {
            return true;
        }
        self[..] == other[..]
    }
}

impl Eq for Blob {}

/// JSON has the bytes as hexadecimal text.
impl Serialize for Blob {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let text: String = self.iter().flat_map(|b| [DIGITS[(b >> 4) as usize] as char, DIGITS[(b & 15) as usize] as char]).collect();
        s.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for Blob {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let digit = |b: u8| (b as char).to_digit(16).map(|v| v as u8);
        let bytes = text.as_bytes().chunks(2).map(|c| Some(digit(c[0])? << 4 | digit(*c.get(1)?)?)).collect::<Option<Vec<u8>>>();
        bytes.map(Self::new).ok_or_else(|| serde::de::Error::custom("the text is not hexadecimal"))
    }
}

impl fmt::Debug for Blob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Blob({} bytes)", self.len)
    }
}

/// Reads big-endian values. Each function checks the remaining length first.
#[derive(Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    pub fn at_end(&self) -> bool {
        self.remaining() == 0
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if n > self.remaining() {
            return Err(format!("{n} bytes are missing at offset {}", self.pos));
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    pub fn skip(&mut self, n: usize) -> Result<(), String> {
        self.take(n).map(|_| ())
    }

    /// All bytes after the current position.
    pub fn rest(&mut self) -> &'a [u8] {
        let s = &self.data[self.pos..];
        self.pos = self.data.len();
        s
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut a = [0; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    pub fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    pub fn flag(&mut self) -> Result<bool, String> {
        Ok(self.u8()? != 0)
    }

    pub fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_be_bytes(self.array()?))
    }

    pub fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_be_bytes(self.array()?))
    }

    pub fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    pub fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_be_bytes(self.array()?))
    }

    pub fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    /// A length with 4 or 8 bytes that must fit in the remaining data.
    pub fn length(&mut self, wide: bool) -> Result<usize, String> {
        let at = self.pos;
        let n = if wide { self.u64()? } else { self.u32()? as u64 };
        if n > self.remaining() as u64 {
            return Err(format!("the length {n} at offset {at} is larger than the data"));
        }
        Ok(n as usize)
    }

    /// A count of entries that need at least `min` bytes each.
    pub fn count(&mut self, n: usize, min: usize) -> Result<usize, String> {
        if n.checked_mul(min).is_none_or(|b| b > self.remaining()) {
            return Err(format!("the count {n} at offset {} is larger than the data", self.pos));
        }
        Ok(n)
    }

    /// A string with a 4-byte count of UTF-16 units. A final zero unit is not part of the text.
    pub fn unicode(&mut self) -> Result<String, String> {
        let n = self.u32()? as usize;
        let n = self.count(n, 2)?;
        let units: Vec<u16> = self.take(n * 2)?.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
        let end = units.iter().rposition(|&u| u != 0).map_or(0, |p| p + 1);
        Ok(String::from_utf16_lossy(&units[..end]))
    }

    /// A string with a 1-byte length. `align` is the multiple of the complete size.
    pub fn pascal(&mut self, align: usize) -> Result<&'a [u8], String> {
        let n = self.u8()? as usize;
        let s = self.take(n)?;
        let pad = (n + 1).next_multiple_of(align) - (n + 1);
        let pad = pad.min(self.remaining());
        self.skip(pad)?;
        Ok(s)
    }
}

/// Appends big-endian values.
pub trait Put {
    fn u8(&mut self, v: u8);
    fn u16(&mut self, v: u16);
    fn i16(&mut self, v: i16);
    fn u32(&mut self, v: u32);
    fn i32(&mut self, v: i32);
    fn u64(&mut self, v: u64);
    fn f32(&mut self, v: f32);
    fn f64(&mut self, v: f64);
    fn put(&mut self, v: &[u8]);
    /// A length with 4 or 8 bytes.
    fn length(&mut self, v: usize, wide: bool);
    /// UTF-16 with a count and without a final zero.
    fn unicode(&mut self, s: &str);
    /// UTF-16 with a count that includes a final zero.
    fn unicode_z(&mut self, s: &str);
    /// A string with a 1-byte length. Longer text is cut. `align` is the multiple of the size.
    fn pascal(&mut self, s: &[u8], align: usize);
    /// Adds zeros until the length since `start` is a multiple of `align`.
    fn pad(&mut self, start: usize, align: usize);
}

impl Put for Vec<u8> {
    fn u8(&mut self, v: u8) {
        self.push(v);
    }

    fn u16(&mut self, v: u16) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn i16(&mut self, v: i16) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn i32(&mut self, v: i32) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn f32(&mut self, v: f32) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn f64(&mut self, v: f64) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn put(&mut self, v: &[u8]) {
        self.extend_from_slice(v);
    }

    fn length(&mut self, v: usize, wide: bool) {
        if wide {
            Put::u64(self, v as u64);
        } else {
            Put::u32(self, v as u32);
        }
    }

    fn unicode(&mut self, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        Put::u32(self, units.len() as u32);
        for u in units {
            Put::u16(self, u);
        }
    }

    fn unicode_z(&mut self, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        Put::u32(self, units.len() as u32 + 1);
        for u in units {
            Put::u16(self, u);
        }
        Put::u16(self, 0);
    }

    fn pascal(&mut self, s: &[u8], align: usize) {
        let start = self.len();
        let s = &s[..s.len().min(255)];
        self.push(s.len() as u8);
        self.extend_from_slice(s);
        self.pad(start, align);
    }

    fn pad(&mut self, start: usize, align: usize) {
        let n = self.len() - start;
        self.resize(start + n.next_multiple_of(align), 0);
    }
}

/// Text for a Pascal string in a PSD file. The format uses the code page of the system that
/// wrote the file. Photoshop on Windows and macOS shares only ASCII, so other characters
/// become `?`. The complete name is in a Unicode field next to the Pascal string.
pub fn to_code_page(s: &str) -> Vec<u8> {
    s.chars().map(|c| if c.is_ascii() && !c.is_ascii_control() { c as u8 } else { b'?' }).collect()
}

/// Reads a Pascal string: UTF-8 when it is valid, otherwise Windows-1252.
pub fn from_code_page(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.trim_end_matches('\0').to_string(),
        Err(_) => bytes.iter().map(|&b| WINDOWS_1252.get(b.wrapping_sub(0x80) as usize).copied().unwrap_or(b as char)).collect(),
    }
}

/// The characters 0x80 to 0x9f of Windows-1252. The other characters are equal to Latin-1.
const WINDOWS_1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜',
    '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reader_checks_each_length() {
        let mut r = Reader::new(&[0, 0, 0, 9, 1, 2]);
        assert!(r.clone().length(false).is_err());
        assert!(r.clone().length(true).is_err());
        assert!(r.clone().unicode().is_err());
        assert!(r.clone().take(7).is_err());
        assert_eq!(r.u32(), Ok(9));
        assert_eq!(r.rest(), &[1, 2]);
        assert!(r.u8().is_err());
        assert!(Reader::new(&[255; 12]).count(usize::MAX, 8).is_err());
    }

    #[test]
    fn strings_have_the_layout_of_the_format() {
        let mut v = Vec::new();
        v.unicode("aß😀");
        assert_eq!(v, [0, 0, 0, 4, 0, 0x61, 0, 0xdf, 0xd8, 0x3d, 0xde, 0x00]);
        assert_eq!(Reader::new(&v).unicode().unwrap(), "aß😀");
        v.clear();
        v.unicode_z("a");
        assert_eq!(v, [0, 0, 0, 2, 0, 0x61, 0, 0]);
        assert_eq!(Reader::new(&v).unicode().unwrap(), "a");
        v.clear();
        v.pascal(b"abcd", 4);
        assert_eq!(v, [4, b'a', b'b', b'c', b'd', 0, 0, 0]);
        let mut r = Reader::new(&v);
        assert_eq!(r.pascal(4).unwrap(), b"abcd");
        assert!(r.at_end());
        assert_eq!(to_code_page("Größe\n"), b"Gr??e?");
        assert_eq!(from_code_page(b"Gr\xf6\xdfe \x80"), "Größe €");
        assert_eq!(from_code_page("Größe".as_bytes()), "Größe");
    }

    #[test]
    fn a_blob_shares_its_buffer() {
        let b = Blob::new(vec![1, 2, 3, 4, 5]);
        let s = b.slice(1..4);
        assert_eq!(&s[..], &[2, 3, 4]);
        assert_eq!(s.slice(1..2), Blob::new(vec![3]));
        assert_eq!(b.from_offset(9).len(), 0);
        assert_eq!(Blob::default(), Blob::new(Vec::new()));
        assert_ne!(b, s);
        assert_eq!(serde_json::to_string(&s).unwrap(), "\"020304\"");
        assert_eq!(serde_json::from_str::<Blob>("\"020304\"").unwrap(), s);
        for bad in ["\"123\"", "\"xy\"", "\"é\""] {
            assert!(serde_json::from_str::<Blob>(bad).is_err());
        }
    }
}
