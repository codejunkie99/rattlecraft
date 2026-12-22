//! Bounds-checked access to big-endian font data.

/// A part of a font file. Each read outside the data gives `None`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Data<'a>(pub &'a [u8]);

impl<'a> Data<'a> {
    pub fn u8(self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }

    pub fn u16(self, at: usize) -> Option<u16> {
        let b = self.0.get(at..at.checked_add(2)?)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn i16(self, at: usize) -> Option<i16> {
        self.u16(at).map(|v| v as i16)
    }

    pub fn u32(self, at: usize) -> Option<u32> {
        let b = self.0.get(at..at.checked_add(4)?)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn tag(self, at: usize) -> Option<[u8; 4]> {
        self.u32(at).map(u32::to_be_bytes)
    }

    /// 16.16 fixed-point number.
    pub fn fixed(self, at: usize) -> Option<f32> {
        self.u32(at).map(|v| v as i32 as f32 / 65536.0)
    }

    /// The data from `at` to the end.
    pub fn from(self, at: usize) -> Option<Data<'a>> {
        self.0.get(at..).filter(|d| !d.is_empty()).map(Data)
    }

    /// The table at the 16-bit offset that is stored at `at`. An offset of zero means "no table".
    pub fn table16(self, at: usize) -> Option<Data<'a>> {
        match self.u16(at)? {
            0 => None,
            offset => self.from(offset as usize),
        }
    }

    /// The table at the 32-bit offset that is stored at `at`.
    pub fn table32(self, at: usize) -> Option<Data<'a>> {
        match self.u32(at)? {
            0 => None,
            offset => self.from(offset as usize),
        }
    }

    pub fn len(self) -> usize {
        self.0.len()
    }
}
