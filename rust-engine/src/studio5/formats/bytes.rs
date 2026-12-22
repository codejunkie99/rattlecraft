//! Bounds-checked access to binary files in big-endian and little-endian byte order.
//!
//! Every read checks the remaining length and returns an error for a short file. A count
//! from a file goes through [`Reader::fits`] before the caller allocates memory for it.

/// A read position in a byte slice.
#[derive(Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    what: &'static str,
}

macro_rules! numbers {
    ($($name:ident, $ty:ty, $from:ident;)+) => {
        $(pub fn $name(&mut self) -> Result<$ty, String> {
            Ok(<$ty>::$from(self.array()?))
        })+
    };
}

impl<'a> Reader<'a> {
    /// `what` names the file format in error messages, for example `ACO`.
    pub fn new(data: &'a [u8], what: &'static str) -> Self {
        Self { data, pos: 0, what }
    }

    pub fn damaged(&self) -> String {
        format!("The {} file is damaged or incomplete", self.what)
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn left(&self) -> usize {
        self.data.len() - self.pos
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.data.len()
    }

    pub fn seek(&mut self, pos: usize) -> Result<(), String> {
        if pos > self.data.len() {
            return Err(self.damaged());
        }
        self.pos = pos;
        Ok(())
    }

    pub fn skip(&mut self, n: usize) -> Result<(), String> {
        self.take(n).map(|_| ())
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        match self.pos.checked_add(n).filter(|&end| end <= self.data.len()) {
            Some(end) => {
                let s = &self.data[self.pos..end];
                self.pos = end;
                Ok(s)
            }
            None => Err(self.damaged()),
        }
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut a = [0; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    /// Checks that `count` records of at least `size` bytes fit in the rest of the file.
    pub fn fits(&self, count: usize, size: usize) -> Result<usize, String> {
        match count.checked_mul(size) {
            Some(n) if n <= self.left() => Ok(count),
            _ => Err(self.damaged()),
        }
    }

    /// The next bytes without a change of the position. Returns fewer bytes at the end.
    pub fn peek(&self, n: usize) -> &'a [u8] {
        &self.data[self.pos..self.pos.saturating_add(n).min(self.data.len())]
    }

    pub fn u8(&mut self) -> Result<u8, String> {
        Ok(self.array::<1>()?[0])
    }

    pub fn i8(&mut self) -> Result<i8, String> {
        Ok(self.u8()? as i8)
    }

    numbers! {
        u16be, u16, from_be_bytes;
        u16le, u16, from_le_bytes;
        i16be, i16, from_be_bytes;
        i16le, i16, from_le_bytes;
        u32be, u32, from_be_bytes;
        u32le, u32, from_le_bytes;
        i32be, i32, from_be_bytes;
        i32le, i32, from_le_bytes;
        u64be, u64, from_be_bytes;
        f32be, f32, from_be_bytes;
        f32le, f32, from_le_bytes;
        f64be, f64, from_be_bytes;
    }

    /// UTF-16 text with `units` code units. The text ends before the first zero.
    pub fn utf16be(&mut self, units: usize) -> Result<String, String> {
        let bytes = self.take(self.fits(units, 2)? * 2)?;
        let v: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).take_while(|&u| u != 0).collect();
        Ok(String::from_utf16_lossy(&v))
    }

    /// Text with a one-byte length. UTF-8 is accepted, and other bytes are read as Latin-1.
    pub fn pascal(&mut self) -> Result<String, String> {
        let n = self.u8()? as usize;
        Ok(text(self.take(n)?))
    }
}

/// Decodes text of an unknown encoding: UTF-8 if it is valid, otherwise Latin-1.
pub fn text(bytes: &[u8]) -> String {
    let bytes = match bytes.iter().position(|&b| b == 0) {
        Some(n) => &bytes[..n],
        None => bytes,
    };
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Decodes a complete text file. The byte order mark selects UTF-8 or UTF-16.
pub fn text_file(bytes: &[u8]) -> String {
    let units = |f: fn([u8; 2]) -> u16| -> String {
        let v: Vec<u16> = bytes[2..].chunks_exact(2).map(|b| f([b[0], b[1]])).collect();
        String::from_utf16_lossy(&v)
    };
    if bytes.starts_with(&[0xff, 0xfe]) {
        units(u16::from_le_bytes)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        units(u16::from_be_bytes)
    } else {
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            Err(_) => bytes.iter().map(|&b| b as char).collect(),
        }
    }
}

/// Appends numbers to a byte vector.
pub trait Put {
    fn put(&mut self, bytes: &[u8]);

    fn u16be(&mut self, v: u16) {
        self.put(&v.to_be_bytes());
    }
    fn u16le(&mut self, v: u16) {
        self.put(&v.to_le_bytes());
    }
    fn i16be(&mut self, v: i16) {
        self.put(&v.to_be_bytes());
    }
    fn u32be(&mut self, v: u32) {
        self.put(&v.to_be_bytes());
    }
    fn u32le(&mut self, v: u32) {
        self.put(&v.to_le_bytes());
    }
    fn i32be(&mut self, v: i32) {
        self.put(&v.to_be_bytes());
    }
    fn f32be(&mut self, v: f32) {
        self.put(&v.to_be_bytes());
    }

    /// UTF-16 text with a zero at the end. Returns the number of code units with the zero.
    fn utf16be_z(&mut self, s: &str) -> usize {
        let mut n = 0;
        for u in s.encode_utf16().chain(std::iter::once(0)) {
            self.u16be(u);
            n += 1;
        }
        n
    }

    /// Text with a one-byte length. The text is cut at a character boundary after 255 bytes.
    fn pascal(&mut self, s: &str) {
        let mut n = s.len().min(255);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.put(&[n as u8]);
        self.put(&s.as_bytes()[..n]);
    }
}

impl Put for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

/// The number of code units of a text with the zero at the end.
pub fn utf16_len_z(s: &str) -> usize {
    s.encode_utf16().count() + 1
}

/// Decodes PackBits data into exactly `size` bytes. Returns `None` if the data is too short
/// or too long.
pub fn unpack_bits(src: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    let mut i = 0;
    while out.len() < size {
        let n = *src.get(i)? as i8;
        i += 1;
        if n >= 0 {
            let run = n as usize + 1;
            out.extend_from_slice(src.get(i..i + run)?);
            i += run;
        } else if n != -128 {
            let v = *src.get(i)?;
            i += 1;
            out.resize(out.len() + 1 + n.unsigned_abs() as usize, v);
        }
    }
    (out.len() == size).then_some(out)
}

/// Encodes one row with PackBits.
pub fn pack_bits(row: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(row.len() + row.len() / 128 + 1);
    let mut i = 0;
    while i < row.len() {
        let mut run = 1;
        while run < 128 && i + run < row.len() && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 2 {
            out.push((257 - run) as u8);
            out.push(row[i]);
            i += run;
            continue;
        }
        let start = i;
        while i < row.len() && i - start < 128 {
            // Stop before a run of three equal bytes. A run of two inside literals costs nothing.
            if i + 2 < row.len() && row[i] == row[i + 1] && row[i] == row[i + 2] {
                break;
            }
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&row[start..i]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_check_the_length() {
        let mut r = Reader::new(&[1, 2, 3, 4, 5], "test");
        assert_eq!(r.u16be(), Ok(0x0102));
        assert_eq!(r.u16le(), Ok(0x0403));
        assert!(r.u16be().is_err());
        assert_eq!(r.left(), 1);
        assert!(r.fits(usize::MAX, 2).is_err());
        assert!(r.take(usize::MAX).is_err());
        assert!(r.seek(6).is_err());
        assert_eq!(r.peek(9), &[5]);
    }

    #[test]
    fn pack_bits_round_trip_and_damaged_data() {
        let mut rows: Vec<Vec<u8>> = vec![vec![], vec![7], vec![7; 300], (0..=255).collect(), vec![1, 1, 2, 2, 3, 3, 3, 3, 4]];
        rows.push((0..1000u32).map(|i| ((i * i) >> 5) as u8 / 16).collect());
        for row in rows {
            let packed = pack_bits(&row);
            assert_eq!(unpack_bits(&packed, row.len()).as_deref(), Some(&row[..]));
            for n in 0..packed.len() {
                assert_eq!(unpack_bits(&packed[..n], row.len()), None);
            }
        }
        assert_eq!(unpack_bits(&[0x81, 9], 100), None, "a run past the end of the row is an error");
        assert_eq!(unpack_bits(&[0x80, 0x00, 5], 1), Some(vec![5]), "-128 is no operation");
    }

    #[test]
    fn text_encodings() {
        assert_eq!(text(b"h\xc3\xb6he\0junk"), "höhe");
        assert_eq!(text(b"h\xf6he"), "höhe");
        assert_eq!(text_file(b"\xef\xbb\xbfabc"), "abc");
        assert_eq!(text_file(b"\xff\xfea\0b\0"), "ab");
        assert_eq!(text_file(b"\xfe\xff\0a\0b"), "ab");
        let mut v = Vec::new();
        assert_eq!(v.utf16be_z("a😀"), 4);
        assert_eq!(Reader::new(&v, "t").utf16be(4).unwrap(), "a😀");
        let mut p = Vec::new();
        p.pascal(&"é".repeat(200));
        assert_eq!(p[0], 254, "the cut is at a character boundary");
    }
}
