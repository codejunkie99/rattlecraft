//! The mask data of a layer record: rectangle, default color, flags and parameters of the user
//! mask and of the vector mask.

use serde::{Deserialize, Serialize};

use super::bytes::{Put, Reader};
use super::model::Rect;

/// Flags of a mask.
pub mod flags {
    /// The position is relative to the layer, so the mask does not move with the layer.
    pub const RELATIVE: u8 = 1;
    pub const DISABLED: u8 = 2;
    pub const INVERT: u8 = 4;
    /// The channel has the picture of the vector mask, and the layer has no user mask.
    pub const FROM_VECTOR: u8 = 8;
    /// Density or feather values follow.
    pub const PARAMETERS: u8 = 16;
}

/// The mask that the user painted, when the layer also has a vector mask. Then channel -2 has
/// the product of both masks, and channel -3 has this mask.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RealMask {
    pub flags: u8,
    pub default_color: u8,
    pub rect: Rect,
}

/// Density is 0 to 255. Feather is in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskParameters {
    pub user_density: Option<u8>,
    pub user_feather: Option<f64>,
    pub vector_density: Option<u8>,
    pub vector_feather: Option<f64>,
}

impl MaskParameters {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaskInfo {
    /// False when the layer has no mask data.
    pub present: bool,
    pub rect: Rect,
    /// The value outside of the rectangle: 0 or 255.
    pub default_color: u8,
    pub flags: u8,
    pub parameters: MaskParameters,
    pub real: Option<RealMask>,
}

impl MaskInfo {
    /// Reads as many parts as the data has.
    pub fn parse(data: &[u8]) -> Self {
        let mut r = Reader::new(data);
        let mut m = Self::default();
        let _ = m.read(&mut r, data.len());
        m
    }

    fn read(&mut self, r: &mut Reader, size: usize) -> Result<(), String> {
        if size < 18 {
            return Ok(());
        }
        self.rect = Rect::read(r)?;
        self.default_color = r.u8()?;
        self.flags = r.u8()?;
        self.present = true;
        // The specification puts the parameters before the real mask. Files of Photoshop have
        // the real mask first. Its size of 18 bytes makes the position clear.
        if size >= 36 && !(self.flags & flags::PARAMETERS != 0 && parameters_fit(r, size, 18) && !parameters_fit(r, size, 36)) {
            self.real = Some(RealMask { flags: r.u8()?, default_color: r.u8()?, rect: Rect::read(r)? });
        }
        if self.flags & flags::PARAMETERS != 0 && !r.at_end() {
            let bits = r.u8()?;
            let p = &mut self.parameters;
            if bits & 1 != 0 {
                p.user_density = Some(r.u8()?);
            }
            if bits & 2 != 0 {
                p.user_feather = Some(r.f64()?).filter(|f| f.is_finite());
            }
            if bits & 4 != 0 {
                p.vector_density = Some(r.u8()?);
            }
            if bits & 8 != 0 {
                p.vector_feather = Some(r.f64()?).filter(|f| f.is_finite());
            }
        }
        Ok(())
    }

    /// The data without its length.
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if !self.present {
            return out;
        }
        let has_parameters = !self.parameters.is_empty();
        let bit = if has_parameters { flags::PARAMETERS } else { 0 };
        self.rect.write(&mut out);
        out.put(&[self.default_color, self.flags & !flags::PARAMETERS | bit]);
        if let Some(real) = &self.real {
            out.put(&[real.flags, real.default_color]);
            real.rect.write(&mut out);
        }
        if has_parameters {
            let p = &self.parameters;
            Put::u8(
                &mut out,
                p.user_density.is_some() as u8
                    | (p.user_feather.is_some() as u8) << 1
                    | (p.vector_density.is_some() as u8) << 2
                    | (p.vector_feather.is_some() as u8) << 3,
            );
            if let Some(d) = p.user_density {
                Put::u8(&mut out, d);
            }
            if let Some(f) = p.user_feather {
                Put::f64(&mut out, f);
            }
            if let Some(d) = p.vector_density {
                Put::u8(&mut out, d);
            }
            if let Some(f) = p.vector_feather {
                Put::f64(&mut out, f);
            }
        }
        out.pad(0, 4);
        out
    }
}

/// True when parameters at the offset `at` end where the data ends.
fn parameters_fit(r: &Reader, size: usize, at: usize) -> bool {
    let mut r = r.clone();
    let bits = r.skip(at.saturating_sub(r.pos())).and_then(|_| r.u8()).unwrap_or(0);
    let end = at + 1 + [1, 8, 1, 8].iter().enumerate().map(|(i, n)| (bits as usize >> i & 1) * n).sum::<usize>();
    (1..16).contains(&bits) && (end..end + 4).contains(&size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mask_data_has_the_layout_of_the_format() {
        let mut m = MaskInfo {
            present: true,
            rect: Rect { top: 1, left: 2, bottom: 30, right: 40 },
            default_color: 255,
            flags: flags::DISABLED,
            ..Default::default()
        };
        let v = m.write();
        assert_eq!(v, [0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 30, 0, 0, 0, 40, 255, 2, 0, 0]);
        assert_eq!(MaskInfo::parse(&v), m);

        m.real = Some(RealMask { flags: 0, default_color: 0, rect: Rect::new(5, 6, 7, 8) });
        let v = m.write();
        assert_eq!(v.len(), 36);
        assert_eq!(MaskInfo::parse(&v), m);

        m.parameters = MaskParameters { user_density: Some(128), vector_feather: Some(2.5), ..Default::default() };
        let v = m.write();
        assert_eq!(v[17], 18);
        assert_eq!(v[36], 1 | 8);
        assert_eq!(v.len(), 48);
        let back = MaskInfo::parse(&v);
        assert_eq!((back.parameters, back.real), (m.parameters, m.real));
        for n in 0..v.len() {
            let _ = MaskInfo::parse(&v[..n]);
        }
        assert!(MaskInfo::parse(&[]).write().is_empty());
        // Four parameters without a real mask also have more than 36 bytes.
        m.real = None;
        m.parameters =
            MaskParameters { user_density: Some(1), user_feather: Some(2.0), vector_density: Some(3), vector_feather: Some(4.0) };
        let back = MaskInfo::parse(&m.write());
        assert_eq!((back.parameters, back.real), (m.parameters, None));
    }
}
