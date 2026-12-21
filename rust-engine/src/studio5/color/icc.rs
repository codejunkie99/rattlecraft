//! Reader for ICC profiles of the versions 2 and 4 (ICC.1:2001-04 and ICC.1:2022).
//!
//! The reader accepts any bytes. It checks each offset and size, limits the size of the
//! tables, and gives an error instead of a wrong profile. Values that the reader keeps are in
//! natural units: XYZ with Y = 1 for white, and Lab with L from 0 to 100.

use std::sync::Arc;

use super::curve::{Curve, Param};
use super::pipeline::{Clut, MAX_CHANNELS, Matrix, Stage};
use super::spaces::{D50, Mat3, Vec3};

/// Press profiles with fine tables have 1 to 10 MB.
pub const MAX_PROFILE_BYTES: usize = 32 << 20;
const MAX_TAGS: usize = 256;
const MAX_CLUT_VALUES: usize = 8 << 20;
const MAX_CURVE_SAMPLES: usize = 65_536;
/// The largest number that the 16-bit encoding of XYZ holds: 1 + 32767/32768.
pub const XYZ_RANGE: f64 = 1.0 + 32767.0 / 32768.0;

pub type Sig = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Space {
    Xyz,
    Lab,
    Gray,
    Rgb,
    Cmyk,
    /// Another space with its signature and number of channels.
    Other(Sig, u8),
}

impl Space {
    pub fn from_sig(sig: Sig) -> Option<Space> {
        let other = |n: u8| Some(Space::Other(sig, n));
        match &sig {
            b"XYZ " => Some(Space::Xyz),
            b"Lab " => Some(Space::Lab),
            b"GRAY" => Some(Space::Gray),
            b"RGB " => Some(Space::Rgb),
            b"CMYK" => Some(Space::Cmyk),
            b"Luv " | b"YCbr" | b"Yxy " | b"HSV " | b"HLS " | b"CMY " => other(3),
            [d, b'C', b'L', b'R'] => match d {
                b'1'..=b'9' => other(d - b'0'),
                b'A'..=b'F' => other(d - b'A' + 10),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn sig(self) -> Sig {
        match self {
            Space::Xyz => *b"XYZ ",
            Space::Lab => *b"Lab ",
            Space::Gray => *b"GRAY",
            Space::Rgb => *b"RGB ",
            Space::Cmyk => *b"CMYK",
            Space::Other(s, _) => s,
        }
    }

    pub fn channels(self) -> usize {
        match self {
            Space::Gray => 1,
            Space::Xyz | Space::Lab | Space::Rgb => 3,
            Space::Cmyk => 4,
            Space::Other(_, n) => n as usize,
        }
    }

    pub fn is_pcs(self) -> bool {
        matches!(self, Space::Xyz | Space::Lab)
    }

    pub fn name(self) -> String {
        match self {
            Space::Gray => "Gray".into(),
            other => text_of(&other.sig()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Input,
    Display,
    Output,
    Link,
    ColorSpace,
    Abstract,
    NamedColor,
}

impl Class {
    fn from_sig(sig: Sig) -> Option<Class> {
        Some(match &sig {
            b"scnr" => Class::Input,
            b"mntr" => Class::Display,
            b"prtr" => Class::Output,
            b"link" => Class::Link,
            b"spac" => Class::ColorSpace,
            b"abst" => Class::Abstract,
            b"nmcl" => Class::NamedColor,
            _ => return None,
        })
    }

    pub fn sig(self) -> Sig {
        *match self {
            Class::Input => b"scnr",
            Class::Display => b"mntr",
            Class::Output => b"prtr",
            Class::Link => b"link",
            Class::ColorSpace => b"spac",
            Class::Abstract => b"abst",
            Class::NamedColor => b"nmcl",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Class::Input => "input",
            Class::Display => "display",
            Class::Output => "output",
            Class::Link => "device link",
            Class::ColorSpace => "color space",
            Class::Abstract => "abstract",
            Class::NamedColor => "named color",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Intent {
    Perceptual,
    #[default]
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

impl Intent {
    pub const NAMES: &'static [&'static str] = &["perceptual", "relativeColorimetric", "saturation", "absoluteColorimetric"];

    pub fn from_index(i: usize) -> Intent {
        [Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation, Intent::AbsoluteColorimetric][i.min(3)]
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[self.index()]
    }
}

/// A color table with its curves and matrix, as one of the types `mft1`, `mft2`, `mAB ` or `mBA `.
#[derive(Clone, Debug)]
pub struct Lut {
    pub inputs: usize,
    pub outputs: usize,
    pub stages: Vec<Stage>,
    /// The type `mft2` stores 16-bit Lab values in the encoding of version 2, also in a
    /// profile of version 4.
    pub legacy_lab: bool,
}

/// Three primaries and three curves: the model of most RGB profiles.
#[derive(Clone, Debug, PartialEq)]
pub struct MatrixModel {
    /// From linear RGB to XYZ. The columns are the primaries.
    pub to_xyz: Mat3,
    /// From device values to linear light.
    pub curves: [Curve; 3],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagInfo {
    pub sig: Sig,
    /// The type signature at the start of the tag data.
    pub kind: Sig,
    pub size: usize,
}

#[derive(Clone, Debug)]
pub struct Profile {
    /// Major version, minor version, bug fix version.
    pub version: (u8, u8, u8),
    pub class: Class,
    pub space: Space,
    /// The connection space. For a device link this is the output space.
    pub pcs: Space,
    pub header_intent: Intent,
    pub description: String,
    pub copyright: String,
    /// The media white point tag, or D50.
    pub white: Vec3,
    /// The adaptation matrix from the real white to D50 (`chad`).
    pub adaptation: Option<Mat3>,
    /// The chromaticities of the channels (`chrm`).
    pub chromaticities: Vec<[f64; 2]>,
    /// Color primaries, transfer curve, matrix and range of ITU-T H.273 (`cicp`).
    pub cicp: Option<[u8; 4]>,
    pub matrix: Option<MatrixModel>,
    pub gray: Option<Curve>,
    /// Tables from device to connection space for the intents 0 to 2.
    pub to_pcs: [Option<Arc<Lut>>; 3],
    /// Tables from connection space to device for the intents 0 to 2.
    pub from_pcs: [Option<Arc<Lut>>; 3],
    pub tags: Vec<TagInfo>,
    pub size: usize,
    /// The MD5 value of the profile as ICC.1 defines it. It identifies the profile in caches.
    pub id: [u8; 16],
}

/// Checked access to big-endian numbers.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn sub(self, offset: usize, len: usize) -> Option<Bytes<'a>> {
        Some(Bytes(self.0.get(offset..offset.checked_add(len)?)?))
    }

    fn after(self, offset: usize) -> Option<Bytes<'a>> {
        Some(Bytes(self.0.get(offset..)?))
    }

    fn u8(self, o: usize) -> Option<u8> {
        self.0.get(o).copied()
    }

    fn u16(self, o: usize) -> Option<u16> {
        Some(u16::from_be_bytes(self.0.get(o..o.checked_add(2)?)?.try_into().ok()?))
    }

    fn u32(self, o: usize) -> Option<u32> {
        Some(u32::from_be_bytes(self.0.get(o..o.checked_add(4)?)?.try_into().ok()?))
    }

    fn size(self, o: usize) -> Option<usize> {
        usize::try_from(self.u32(o)?).ok()
    }

    fn sig(self, o: usize) -> Option<Sig> {
        self.0.get(o..o.checked_add(4)?)?.try_into().ok()
    }

    /// A signed number with 16 fraction bits.
    fn fixed(self, o: usize) -> Option<f64> {
        Some(self.u32(o)? as i32 as f64 / 65536.0)
    }

    fn fixed3(self, o: usize) -> Option<Vec3> {
        Some([self.fixed(o)?, self.fixed(o + 4)?, self.fixed(o + 8)?])
    }
}

/// Printable text of a signature, for messages.
pub fn text_of(sig: &Sig) -> String {
    if sig.iter().all(|c| (0x20..0x7f).contains(c)) {
        String::from_utf8_lossy(sig).trim_end().to_string()
    } else {
        format!("0x{:08x}", u32::from_be_bytes(*sig))
    }
}

impl Profile {
    pub fn parse(data: &[u8]) -> Result<Profile, String> {
        let bad = |what: &str| format!("The ICC profile is not valid: {what}");
        if data.len() > MAX_PROFILE_BYTES {
            return Err(bad("it is larger than 32 MB"));
        }
        let all = Bytes(data);
        if data.len() < 132 || all.sig(36) != Some(*b"acsp") {
            return Err(bad("it has no profile header"));
        }
        // Some files have more bytes after the profile, for example padding.
        let declared = all.size(0).unwrap_or(0);
        let b = all.sub(0, declared.clamp(132, data.len())).ok_or_else(|| bad("the size is wrong"))?;
        let version = (b.0[8], b.0[9] >> 4, b.0[9] & 15);
        if !matches!(version.0, 2 | 4) {
            return Err(format!("ICC profiles of version {} are not supported. Use version 2 or 4.", version.0));
        }
        let sig_at = |o: usize| b.sig(o).unwrap_or_default();
        let class = Class::from_sig(sig_at(12)).ok_or_else(|| bad(&format!("unknown class {}", text_of(&sig_at(12)))))?;
        let space = Space::from_sig(sig_at(16)).ok_or_else(|| bad(&format!("unknown color space {}", text_of(&sig_at(16)))))?;
        let pcs = Space::from_sig(sig_at(20)).ok_or_else(|| bad(&format!("unknown connection space {}", text_of(&sig_at(20)))))?;
        if class != Class::Link && !pcs.is_pcs() {
            return Err(bad("the connection space is not XYZ or Lab"));
        }
        let count = b.size(128).unwrap_or(0);
        if count > MAX_TAGS {
            return Err(bad("it has too many tags"));
        }

        let mut table: Vec<(Sig, Bytes)> = Vec::with_capacity(count);
        let mut tags = Vec::with_capacity(count);
        for i in 0..count {
            let o = 132 + 12 * i;
            let (Some(sig), Some(offset), Some(size)) = (b.sig(o), b.size(o + 4), b.size(o + 8)) else {
                return Err(bad("the tag table is cut"));
            };
            // A tag outside the file is missing. The profile is still useful without a tag that
            // only informs, and the checks below find a missing color tag.
            let Some(t) = b.sub(offset, size) else { continue };
            table.push((sig, t));
            tags.push(TagInfo { sig, kind: t.sig(0).unwrap_or_default(), size });
        }
        let tag = |sig: &Sig| table.iter().find(|t| t.0 == *sig).map(|t| t.1);
        let damaged = |sig: &Sig| bad(&format!("the tag {} is damaged", text_of(sig)));

        let curve = |sig: &Sig| -> Result<Option<Curve>, String> {
            tag(sig).map(|t| parse_curve(t).map(|c| c.0).ok_or_else(|| damaged(sig))).transpose()
        };
        let xyz = |sig: &Sig| -> Option<Vec3> {
            let t = tag(sig)?;
            if t.sig(0)? != *b"XYZ " { None } else { t.fixed3(8) }
        };

        let mut matrix = None;
        if space == Space::Rgb && pcs == Space::Xyz {
            let columns = (xyz(b"rXYZ"), xyz(b"gXYZ"), xyz(b"bXYZ"));
            let curves = (curve(b"rTRC")?, curve(b"gTRC")?, curve(b"bTRC")?);
            if let ((Some(r), Some(g), Some(b)), (Some(cr), Some(cg), Some(cb))) = (columns, curves) {
                let to_xyz = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
                matrix = Some(MatrixModel { to_xyz, curves: [cr, cg, cb] });
            }
        }
        let gray = if space == Space::Gray { curve(b"kTRC")? } else { None };

        // Several tags can use the same data. Read each table one time.
        let mut read: Vec<(*const u8, usize, Arc<Lut>)> = Vec::new();
        let mut lut = |sig: &Sig, from: Space, to: Space| -> Result<Option<Arc<Lut>>, String> {
            let Some(t) = tag(sig) else { return Ok(None) };
            let key = (t.0.as_ptr(), t.0.len());
            let known = read.iter().find(|r| (r.0, r.1) == key).map(|r| r.2.clone());
            let lut = match known {
                Some(l) => l,
                None => {
                    let l = Arc::new(parse_lut(t, from == Space::Xyz).ok_or_else(|| damaged(sig))?);
                    read.push((key.0, key.1, l.clone()));
                    l
                }
            };
            if (lut.inputs, lut.outputs) != (from.channels(), to.channels()) {
                return Err(damaged(sig));
            }
            Ok(Some(lut))
        };
        let to_pcs = [lut(b"A2B0", space, pcs)?, lut(b"A2B1", space, pcs)?, lut(b"A2B2", space, pcs)?];
        let from_pcs = if class == Class::Link {
            [None, None, None]
        } else {
            [lut(b"B2A0", pcs, space)?, lut(b"B2A1", pcs, space)?, lut(b"B2A2", pcs, space)?]
        };

        let has_color = matrix.is_some() || gray.is_some() || to_pcs.iter().chain(&from_pcs).any(Option::is_some);
        if !has_color {
            return Err(bad(if class == Class::NamedColor {
                "it contains only named colors"
            } else {
                "it has no color data"
            }));
        }
        let description = [b"desc", b"dscm"]
            .into_iter()
            .filter_map(|s| tag(s).and_then(parse_text))
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| "Profile without a name".into());
        let adaptation = tag(b"chad").filter(|t| t.sig(0) == Some(*b"sf32")).and_then(|t| {
            Some([t.fixed3(8)?, t.fixed3(20)?, t.fixed3(32)?])
        });
        Ok(Profile {
            version,
            class,
            space,
            pcs,
            header_intent: Intent::from_index(b.size(64).map_or(0, |v| v & 0xffff)),
            description,
            copyright: tag(b"cprt").and_then(parse_text).unwrap_or_default(),
            white: xyz(b"wtpt").filter(|w| w.iter().all(|v| *v > 0.0)).unwrap_or(D50),
            adaptation,
            chromaticities: tag(b"chrm").and_then(parse_chromaticities).unwrap_or_default(),
            cicp: tag(b"cicp").filter(|t| t.sig(0) == Some(*b"cicp")).and_then(|t| t.sig(8)),
            matrix,
            gray,
            to_pcs,
            from_pcs,
            tags,
            size: b.0.len(),
            id: profile_id(b.0),
        })
    }

    /// The same primaries without curves, for pixels that hold linear light. `None` when the
    /// profile has no primaries.
    pub fn linear(&self) -> Option<Profile> {
        let to_xyz = self.matrix.as_ref()?.to_xyz;
        let mut p = self.clone();
        p.matrix = Some(MatrixModel { to_xyz, curves: [Curve::Linear, Curve::Linear, Curve::Linear] });
        (p.to_pcs, p.from_pcs) = (Default::default(), Default::default());
        // Another identity for the caches.
        p.id.iter_mut().for_each(|b| *b = !*b);
        Some(p)
    }

    pub fn is_link(&self) -> bool {
        matches!(self.class, Class::Link | Class::Abstract)
    }

    /// The table from device to connection space. An intent without a table uses another one.
    pub fn to_pcs_lut(&self, intent: Intent) -> Option<&Arc<Lut>> {
        pick(&self.to_pcs, intent)
    }

    pub fn from_pcs_lut(&self, intent: Intent) -> Option<&Arc<Lut>> {
        pick(&self.from_pcs, intent)
    }

    /// True when the profile can convert colors from the device.
    pub fn can_read(&self) -> bool {
        self.matrix.is_some() || self.gray.is_some() || self.to_pcs.iter().any(Option::is_some)
    }

    /// True when the profile can convert colors to the device.
    pub fn can_write(&self) -> bool {
        !self.is_link() && (self.matrix.is_some() || self.gray.is_some() || self.from_pcs.iter().any(Option::is_some))
    }
}

/// Absolute colorimetry uses the table for relative colorimetry.
fn pick(tables: &[Option<Arc<Lut>>; 3], intent: Intent) -> Option<&Arc<Lut>> {
    let wanted = match intent {
        Intent::Perceptual => 0,
        Intent::RelativeColorimetric | Intent::AbsoluteColorimetric => 1,
        Intent::Saturation => 2,
    };
    tables[wanted].as_ref().or_else(|| tables.iter().flatten().next())
}

/// Reads `curv` or `para`. Returns the curve and the length of its data.
fn parse_curve(t: Bytes) -> Option<(Curve, usize)> {
    match &t.sig(0)? {
        b"curv" => {
            let n = t.size(8)?;
            if n > MAX_CURVE_SAMPLES {
                return None;
            }
            let data = t.sub(12, n * 2)?;
            let curve = match n {
                0 => Curve::Linear,
                1 => {
                    // A gamma of 0 makes no sense. Some damaged profiles have it.
                    let g = data.u16(0)?;
                    if g == 0 {
                        return None;
                    }
                    Curve::gamma(g as f64 / 256.0)
                }
                _ => Curve::table(samples16(data)),
            };
            Some((curve, 12 + n * 2))
        }
        b"para" => {
            let kind = t.u16(8)?;
            let n = *[1usize, 3, 4, 5, 7].get(kind as usize)?;
            let mut p = [0f64; 7];
            for (i, v) in p.iter_mut().enumerate().take(n) {
                *v = t.fixed(12 + 4 * i)?;
            }
            let [g, a, b, c, d, e, f] = p;
            // Types 1 and 2 have a flat part below -b/a.
            let edge = if a != 0.0 { -b / a } else { f64::NEG_INFINITY };
            let param = match kind {
                0 => Param { g, a: 1.0, b: 0.0, c: 0.0, d: 0.0, e: 0.0, f: 0.0 },
                1 => Param { g, a, b, c: 0.0, d: edge, e: 0.0, f: 0.0 },
                2 => Param { g, a, b, c: 0.0, d: edge, e: c, f: c },
                3 => Param { g, a, b, c, d, e: 0.0, f: 0.0 },
                _ => Param { g, a, b, c, d, e, f },
            };
            let linear = param == Param { g: 1.0, a: 1.0, b: 0.0, c: 0.0, d: 0.0, e: 0.0, f: 0.0 };
            Some((if linear { Curve::Linear } else { Curve::Param(param) }, 12 + 4 * n))
        }
        _ => None,
    }
}

fn samples16(b: Bytes) -> Vec<f32> {
    b.0.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]]) as f32 / 65535.0).collect()
}

fn samples8(b: Bytes) -> Vec<f32> {
    b.0.iter().map(|&v| v as f32 / 255.0).collect()
}

fn clut_size(grid: &[usize], outputs: usize) -> Option<usize> {
    let size = grid.iter().try_fold(outputs, |s, &n| s.checked_mul(n))?;
    (size <= MAX_CLUT_VALUES).then_some(size)
}

fn parse_lut(t: Bytes, input_is_xyz: bool) -> Option<Lut> {
    let kind = t.sig(0)?;
    let (inputs, outputs) = (t.u8(8)? as usize, t.u8(9)? as usize);
    if inputs == 0 || outputs == 0 || inputs >= MAX_CHANNELS || outputs >= MAX_CHANNELS {
        return None;
    }
    let mut stages = Vec::new();
    match &kind {
        b"mft1" | b"mft2" => {
            let wide = kind == *b"mft2";
            let nodes = t.u8(10)? as usize;
            if input_is_xyz && inputs == 3 {
                let m = [t.fixed3(12)?, t.fixed3(24)?, t.fixed3(36)?];
                stages.push(Stage::Matrix(Matrix::new3(m, [0.0; 3])));
            }
            let (n, m, mut at) = if wide { (t.u16(48)? as usize, t.u16(50)? as usize, 52) } else { (256, 256, 48) };
            if !(2..=4096).contains(&n) || !(2..=4096).contains(&m) {
                return None;
            }
            let width = if wide { 2 } else { 1 };
            let mut take = |count: usize| -> Option<Vec<f32>> {
                let part = t.sub(at, count.checked_mul(width)?)?;
                at += count * width;
                Some(if wide { samples16(part) } else { samples8(part) })
            };
            let split = |v: Vec<f32>, n: usize| -> Arc<[Curve]> { v.chunks(n).map(|c| Curve::table(c.to_vec())).collect() };
            stages.push(Stage::Curves(split(take(n * inputs)?, n)));
            if nodes == 0 {
                // An old form of an identity: only curves and no table.
                if inputs != outputs {
                    return None;
                }
            } else {
                let grid = vec![nodes; inputs];
                let values = take(clut_size(&grid, outputs)?)?;
                stages.push(Stage::Clut { table: Arc::new(Clut::new(grid, outputs, values)?), trilinear: false });
            }
            stages.push(Stage::Curves(split(take(m * outputs)?, m)));
            Some(Lut { inputs, outputs, stages, legacy_lab: wide })
        }
        b"mAB " | b"mBA " => {
            let to_pcs = kind == *b"mAB ";
            let offset = |i: usize| t.size(12 + 4 * i);
            let (b_at, matrix_at, m_at, clut_at, a_at) = (offset(0)?, offset(1)?, offset(2)?, offset(3)?, offset(4)?);
            // The A curves are on the device side. The B and M curves and the matrix are on the
            // side of the connection space.
            let (device, pcs) = if to_pcs { (inputs, outputs) } else { (outputs, inputs) };
            let curves = |at: usize, n: usize| -> Option<Option<Stage>> {
                if at == 0 {
                    return Some(None);
                }
                let (mut list, mut at) = (Vec::with_capacity(n), at);
                for _ in 0..n {
                    let (c, len) = parse_curve(t.after(at)?)?;
                    list.push(c);
                    at = at.checked_add(len.next_multiple_of(4))?;
                }
                Some(Some(Stage::Curves(list.into())))
            };
            let matrix = || -> Option<Option<Stage>> {
                if matrix_at == 0 {
                    return Some(None);
                }
                if pcs != 3 {
                    return None;
                }
                let m = t.sub(matrix_at, 48)?;
                Some(Some(Stage::Matrix(Matrix::new3([m.fixed3(0)?, m.fixed3(12)?, m.fixed3(24)?], m.fixed3(36)?))))
            };
            let clut = || -> Option<Option<Stage>> {
                if clut_at == 0 {
                    return (inputs == outputs).then_some(None);
                }
                let head = t.sub(clut_at, 20)?;
                let grid: Vec<usize> = head.0[..inputs].iter().map(|&n| n as usize).collect();
                let count = clut_size(&grid, outputs)?;
                let values = match head.u8(16)? {
                    1 => samples8(t.sub(clut_at + 20, count)?),
                    2 => samples16(t.sub(clut_at + 20, count.checked_mul(2)?)?),
                    _ => return None,
                };
                Some(Some(Stage::Clut { table: Arc::new(Clut::new(grid, outputs, values)?), trilinear: false }))
            };
            let list = if to_pcs {
                [curves(a_at, device)?, clut()?, curves(m_at, pcs)?, matrix()?, curves(b_at, pcs)?]
            } else {
                [curves(b_at, pcs)?, matrix()?, curves(m_at, pcs)?, clut()?, curves(a_at, device)?]
            };
            stages.extend(list.into_iter().flatten());
            Some(Lut { inputs, outputs, stages, legacy_lab: false })
        }
        _ => None,
    }
}

fn parse_chromaticities(t: Bytes) -> Option<Vec<[f64; 2]>> {
    if t.sig(0)? != *b"chrm" {
        return None;
    }
    let n = (t.u16(8)? as usize).min(MAX_CHANNELS);
    (0..n)
        .map(|i| Some([t.u32(12 + 8 * i)? as f64 / 65536.0, t.u32(16 + 8 * i)? as f64 / 65536.0]))
        .collect()
}

/// Reads `text`, `desc` or `mluc`. A text with several languages gives English when it exists.
fn parse_text(t: Bytes) -> Option<String> {
    let clean = |s: &str| {
        let s = s.split('\0').next().unwrap_or("").trim();
        s.chars().filter(|c| !c.is_control()).take(1000).collect::<String>()
    };
    let utf16 = |b: Bytes| {
        let units: Vec<u16> = b.0.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        clean(&String::from_utf16_lossy(&units))
    };
    match &t.sig(0)? {
        b"text" => Some(clean(&String::from_utf8_lossy(t.after(8)?.0))),
        b"desc" => {
            let n = t.size(8)?.min(t.0.len().checked_sub(12)?);
            let ascii = clean(&String::from_utf8_lossy(t.sub(12, n)?.0));
            if !ascii.is_empty() {
                return Some(ascii);
            }
            let units = t.size(12 + n + 4)?;
            Some(utf16(t.sub(12 + n + 8, units.checked_mul(2)?)?))
        }
        b"mluc" => {
            let count = t.size(8)?.min(1000);
            let step = t.size(12)?.max(12);
            let mut best: Option<(u8, String)> = None;
            for i in 0..count {
                let Some(r) = step.checked_mul(i).and_then(|o| o.checked_add(16)).and_then(|o| t.sub(o, 12)) else { break };
                let Some(s) = r.size(4).zip(r.size(8)).and_then(|(len, at)| t.sub(at, len)) else { continue };
                let score = match (r.sub(0, 2)?.0, r.sub(2, 2)?.0) {
                    (b"en", b"US") => 3,
                    (b"en", _) => 2,
                    _ => 1,
                };
                if best.as_ref().is_none_or(|b| b.0 < score) {
                    best = Some((score, utf16(s)));
                }
            }
            best.map(|b| b.1)
        }
        _ => None,
    }
}

/// The profile ID: MD5 with the flags, the intent and the ID in the header set to zero.
pub fn profile_id(data: &[u8]) -> [u8; 16] {
    let mut head = [0u8; 128];
    let n = data.len().min(128);
    head[..n].copy_from_slice(&data[..n]);
    for r in [44..48, 64..68, 84..100] {
        head[r].fill(0);
    }
    let mut md5 = Md5::new();
    md5.update(&head[..n]);
    md5.update(&data[n..]);
    md5.finish()
}

/// MD5 (RFC 1321). ICC requires it for the profile ID. It is not for security.
struct Md5 {
    state: [u32; 4],
    len: u64,
    rest: Vec<u8>,
}

static MD5_K: std::sync::LazyLock<[u32; 64]> =
    std::sync::LazyLock::new(|| std::array::from_fn(|i| (((i + 1) as f64).sin().abs() * 4_294_967_296.0) as u32));

impl Md5 {
    fn new() -> Self {
        Self { state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476], len: 0, rest: Vec::new() }
    }

    fn block(state: &mut [u32; 4], b: &[u8]) {
        const S: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
        let k = &*MD5_K;
        let word = |i: usize| u32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]);
        let [mut a, mut bb, mut c, mut d] = *state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((bb & c) | (!bb & d), i),
                1 => ((d & bb) | (!d & c), (5 * i + 1) % 16),
                2 => (bb ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (bb | !d), (7 * i) % 16),
            };
            let sum = a.wrapping_add(f).wrapping_add(k[i]).wrapping_add(word(g));
            (a, d, c) = (d, c, bb);
            bb = bb.wrapping_add(sum.rotate_left(S[i / 16][i % 4]));
        }
        for (s, v) in state.iter_mut().zip([a, bb, c, d]) {
            *s = s.wrapping_add(v);
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.len += data.len() as u64;
        let mut data = data;
        if !self.rest.is_empty() {
            let need = (64 - self.rest.len()).min(data.len());
            self.rest.extend_from_slice(&data[..need]);
            data = &data[need..];
            if self.rest.len() < 64 {
                return;
            }
            Self::block(&mut self.state, &self.rest);
            self.rest.clear();
        }
        let blocks = data.chunks_exact(64);
        self.rest.extend_from_slice(blocks.remainder());
        for b in blocks {
            Self::block(&mut self.state, b);
        }
    }

    fn finish(mut self) -> [u8; 16] {
        let bits = self.len.wrapping_mul(8);
        self.rest.push(0x80);
        while self.rest.len() % 64 != 56 {
            self.rest.push(0);
        }
        self.rest.extend_from_slice(&bits.to_le_bytes());
        for b in self.rest.chunks_exact(64) {
            Self::block(&mut self.state, b);
        }
        let mut out = [0; 16];
        for (o, s) in out.chunks_exact_mut(4).zip(self.state) {
            o.copy_from_slice(&s.to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
pub(super) fn md5(data: &[u8]) -> [u8; 16] {
    let mut m = Md5::new();
    // Different part sizes must give the same value.
    for part in data.chunks(37) {
        m.update(part);
    }
    m.finish()
}
