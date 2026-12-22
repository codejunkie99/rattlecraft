//! Adjustment layers: all parameters of each kind, and the nearest adjustment of the base
//! format.

use serde::{Deserialize, Serialize};

use super::bytes::{Blob, Put, Reader};
use super::color::{self, FileColor};
use super::model::{Block, Blocks};
use crate::rt_core::algo::eval_adjustment_pixel;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::AdjustmentParams;
use crate::studio5::descriptor::{self, Descriptor, Item};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Adjustment {
    BrightnessContrast(BrightnessContrast),
    Levels(Levels),
    Curves(Curves),
    Exposure(Exposure),
    Vibrance(Vibrance),
    HueSaturation(HueSaturation),
    ColorBalance(ColorBalance),
    BlackWhite(BlackWhite),
    PhotoFilter(PhotoFilter),
    ChannelMixer(ChannelMixer),
    ColorLookup(ColorLookup),
    Invert,
    /// The number of levels, 2 to 255.
    Posterize(u16),
    /// The level, 1 to 255.
    Threshold(u16),
    GradientMap(GradientMap),
    SelectiveColor(SelectiveColor),
}

/// Brightness -150 to 150, contrast -50 to 100. With `legacy` both are -100 to 100.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrightnessContrast {
    pub brightness: i32,
    pub contrast: i32,
    /// The mean value of the image that "Auto" uses.
    pub mean: i32,
    pub lab_only: bool,
    pub legacy: bool,
    pub auto: bool,
}

impl Default for BrightnessContrast {
    fn default() -> Self {
        Self { brightness: 0, contrast: 0, mean: 127, lab_only: false, legacy: false, auto: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelsRecord {
    pub in_black: u16,
    pub in_white: u16,
    pub out_black: u16,
    pub out_white: u16,
    /// 10 to 999. 100 is a gamma of 1.
    pub gamma_x100: u16,
}

impl Default for LevelsRecord {
    fn default() -> Self {
        Self { in_black: 0, in_white: 255, out_black: 0, out_white: 255, gamma_x100: 100 }
    }
}

/// Record 0 is for all channels, and record `n` is for channel `n`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Levels {
    pub records: Vec<LevelsRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Curve {
    /// 0 is for all channels, and `n` is for channel `n`.
    pub channel: u16,
    /// Input and output, 0 to 255.
    pub points: Vec<(u16, u16)>,
    /// 256 output values of a curve from the pencil tool. Then `points` is empty.
    pub map: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curves {
    pub curves: Vec<Curve>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Exposure {
    /// In stops, -20 to 20.
    pub exposure: f32,
    pub offset: f32,
    pub gamma: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Vibrance {
    pub vibrance: i32,
    pub saturation: i32,
}

/// Settings for a range of colors: the limits in degrees, then hue, saturation and lightness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HueRange {
    /// Start of the fade, start, end, end of the fade.
    pub limits: [i16; 4],
    pub settings: [i16; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HueSaturation {
    pub colorize: bool,
    /// Hue, saturation and lightness for "Colorize".
    pub colorization: [i16; 3],
    pub master: [i16; 3],
    /// Reds, yellows, greens, cyans, blues, magentas.
    pub ranges: [HueRange; 6],
}

impl Default for HueSaturation {
    fn default() -> Self {
        let range = |a, b, c, d| HueRange { limits: [a, b, c, d], settings: [0; 3] };
        Self {
            colorize: false,
            colorization: [0, 25, 0],
            master: [0; 3],
            ranges: [
                range(315, 345, 15, 45),
                range(15, 45, 75, 105),
                range(75, 105, 135, 165),
                range(135, 165, 195, 225),
                range(195, 225, 255, 285),
                range(255, 285, 315, 345),
            ],
        }
    }
}

/// Cyan-red, magenta-green and yellow-blue, each -100 to 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorBalance {
    pub shadows: [i16; 3],
    pub midtones: [i16; 3],
    pub highlights: [i16; 3],
    pub preserve_luminosity: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlackWhite {
    pub reds: i32,
    pub yellows: i32,
    pub greens: i32,
    pub cyans: i32,
    pub blues: i32,
    pub magentas: i32,
    pub tint: bool,
    pub tint_color: [u8; 3],
    pub preset: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoFilter {
    pub color: FileColor,
    /// True for version 3 of the block. It has Lab values with 32 bits.
    pub wide_lab: Option<[i32; 3]>,
    /// Percent.
    pub density: u32,
    pub preserve_luminosity: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelMixer {
    pub monochrome: bool,
    /// For each output channel: 4 input channels and the constant, in percent. The first row
    /// is the gray output when `monochrome` is set.
    pub rows: Vec<[i16; 5]>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorLookup {
    /// `3DLUT`, `abstractProfile` or `deviceLinkProfile`.
    pub kind: String,
    pub name: String,
    pub dither: bool,
    /// An ICC profile that contains the table.
    pub profile: Option<Blob>,
    /// `LUTFormatCUBE`, `LUTFormatLOOK` or `LUTFormat3DL`.
    pub format: Option<String>,
    pub data_order: Option<String>,
    pub table_order: Option<String>,
    /// The content of the table file.
    pub data: Option<Blob>,
    pub file_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientMap {
    /// The block version: 1 or 3.
    pub version: u16,
    pub reverse: bool,
    pub dither: bool,
    /// The interpolation method of version 3, for example `Gcls`.
    pub method: Option<[u8; 4]>,
    pub name: String,
    /// Location (0 to 4096), midpoint in percent, and color.
    pub colors: Vec<(u32, u32, FileColor)>,
    /// Location, midpoint in percent, and opacity from 0 to 255.
    pub opacity: Vec<(u32, u32, u16)>,
    /// The bytes after the stops: smoothness and the parameters of a noise gradient.
    pub rest: Blob,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectiveColor {
    /// The absolute method. Otherwise the values are relative.
    pub absolute: bool,
    /// Cyan, magenta, yellow and black in percent, for each of: reds, yellows, greens, cyans,
    /// blues, magentas, whites, neutrals, blacks.
    pub ranges: [[i16; 4]; 9],
}

impl Default for Curves {
    fn default() -> Self {
        Self { curves: vec![Curve { channel: 0, points: vec![(0, 0), (255, 255)], map: Vec::new() }] }
    }
}

/// The keys of the blocks for adjustments. A layer with one of these blocks is an adjustment
/// layer.
pub const KEYS: [&[u8; 4]; 17] = [
    b"levl", b"curv", b"CgEd", b"brit", b"expA", b"vibA", b"hue2", b"hue ", b"blnc", b"blwh", b"phfl", b"mixr", b"clrL", b"nvrt", b"post", b"thrs",
    b"grdm",
];

fn versioned(data: &[u8]) -> Result<Descriptor, String> {
    Descriptor::parse_versioned(data).map(|d| d.0)
}

fn int(d: &Descriptor, key: &str, default: i32) -> i32 {
    d.number(key).filter(|v| v.is_finite()).map_or(default, |v| v.round() as i32)
}

impl Adjustment {
    /// The adjustment of a layer. `None`: the layer has no adjustment block. An error means
    /// that the block is damaged or has an unknown version.
    pub fn read(blocks: &Vec<Block>) -> Option<Result<Self, String>> {
        let key = KEYS.into_iter().chain([b"selc"]).find(|k| blocks.block(k).is_some())?;
        let data = blocks.block(key)?;
        Some(Self::read_block(key, data, blocks))
    }

    fn read_block(key: &[u8; 4], data: &[u8], blocks: &Vec<Block>) -> Result<Self, String> {
        let mut r = Reader::new(data);
        let version = |r: &mut Reader, known: &[u16]| {
            let v = r.u16()?;
            if known.contains(&v) { Ok(v) } else { Err(format!("version {v} of the block is unknown")) }
        };
        Ok(match key {
            b"levl" => Self::Levels(Levels::read(&mut r)?),
            b"curv" => Self::Curves(Curves::read(&mut r)?),
            b"brit" | b"CgEd" => {
                let mut b = BrightnessContrast { legacy: true, ..Default::default() };
                if let Some(old) = blocks.block(b"brit") {
                    let mut r = Reader::new(old);
                    (b.brightness, b.contrast, b.mean) = (r.i16()? as i32, r.i16()? as i32, r.i16()? as i32);
                    b.lab_only = r.flag()?;
                }
                // Newer versions of Photoshop put the correct values into this block.
                if let Some(d) = blocks.block(b"CgEd").and_then(|d| versioned(d).ok()) {
                    b.brightness = int(&d, "Brgh", b.brightness);
                    b.contrast = int(&d, "Cntr", b.contrast);
                    b.mean = int(&d, "means", b.mean);
                    b.lab_only = d.bool("Lab ").unwrap_or(b.lab_only);
                    b.legacy = d.bool("useLegacy").unwrap_or(false);
                    b.auto = d.bool("Auto").unwrap_or(false);
                }
                Self::BrightnessContrast(b)
            }
            b"expA" => {
                version(&mut r, &[1])?;
                let mut f = || r.f32().map(|v| if v.is_finite() { v } else { 0.0 });
                Self::Exposure(Exposure { exposure: f()?, offset: f()?, gamma: f()? })
            }
            b"vibA" => {
                let d = versioned(data)?;
                Self::Vibrance(Vibrance { vibrance: int(&d, "vibrance", 0), saturation: int(&d, "Strt", 0) })
            }
            b"hue2" | b"hue " => {
                version(&mut r, &[2])?;
                let mut h = HueSaturation { colorize: r.flag()?, ..Default::default() };
                r.skip(1)?;
                let mut three = || Ok::<_, String>([r.i16()?, r.i16()?, r.i16()?]);
                (h.colorization, h.master) = (three()?, three()?);
                for range in &mut h.ranges {
                    range.limits = [r.i16()?, r.i16()?, r.i16()?, r.i16()?];
                    range.settings = [r.i16()?, r.i16()?, r.i16()?];
                }
                Self::HueSaturation(h)
            }
            b"blnc" => {
                let mut three = || Ok::<_, String>([r.i16()?, r.i16()?, r.i16()?]);
                let (shadows, midtones, highlights) = (three()?, three()?, three()?);
                let preserve_luminosity = r.flag().unwrap_or(true);
                Self::ColorBalance(ColorBalance { shadows, midtones, highlights, preserve_luminosity })
            }
            b"blwh" => {
                let d = versioned(data)?;
                Self::BlackWhite(BlackWhite {
                    reds: int(&d, "Rd  ", 40),
                    yellows: int(&d, "Yllw", 60),
                    greens: int(&d, "Grn ", 40),
                    cyans: int(&d, "Cyn ", 60),
                    blues: int(&d, "Bl  ", 20),
                    magentas: int(&d, "Mgnt", 80),
                    tint: d.bool("useTint").unwrap_or(false),
                    tint_color: d.descriptor("tintColor").and_then(color::from_descriptor).unwrap_or([225, 211, 179]),
                    preset: d.text("blackAndWhitePresetFileName").unwrap_or("").to_string(),
                })
            }
            b"phfl" => {
                let mut f = PhotoFilter { color: FileColor::default(), wide_lab: None, density: 0, preserve_luminosity: true };
                if version(&mut r, &[2, 3])? == 3 {
                    f.wide_lab = Some([r.i32()?, r.i32()?, r.i32()?]);
                } else {
                    f.color = FileColor::read(&mut r)?;
                }
                (f.density, f.preserve_luminosity) = (r.u32()?.min(100), r.flag()?);
                Self::PhotoFilter(f)
            }
            b"mixr" => {
                version(&mut r, &[1])?;
                let monochrome = r.u16()? != 0;
                let mut rows = Vec::new();
                while r.remaining() >= 10 && rows.len() < 8 {
                    rows.push([r.i16()?, r.i16()?, r.i16()?, r.i16()?, r.i16()?]);
                }
                if rows.is_empty() {
                    return Err("the block has no values".into());
                }
                Self::ChannelMixer(ChannelMixer { monochrome, rows })
            }
            b"clrL" => {
                version(&mut r, &[1])?;
                let d = versioned(r.rest())?;
                let owned = |k: &str| d.enumeration(k).map(str::to_string);
                let raw = |k: &str| match d.get(k) {
                    Some(Item::Raw(v)) => Some(Blob::new(v.clone())),
                    _ => None,
                };
                Self::ColorLookup(ColorLookup {
                    kind: owned("lookupType").unwrap_or_else(|| "3DLUT".into()),
                    name: d.text("Nm  ").unwrap_or("").to_string(),
                    dither: d.bool("Dthr").unwrap_or(true),
                    profile: raw("profile"),
                    format: owned("LUTFormat"),
                    data_order: owned("dataOrder"),
                    table_order: owned("tableOrder"),
                    data: raw("LUT3DFileData"),
                    file_name: d.text("LUT3DFileName").map(str::to_string),
                })
            }
            b"nvrt" => Self::Invert,
            b"post" => Self::Posterize(r.u16()?),
            b"thrs" => Self::Threshold(r.u16()?),
            b"grdm" => Self::GradientMap(GradientMap::read(&mut r)?),
            _ => {
                version(&mut r, &[1])?;
                let absolute = r.u16()? != 0;
                r.skip(8)?;
                let mut ranges = [[0i16; 4]; 9];
                for v in ranges.iter_mut().flatten() {
                    *v = r.i16()?;
                }
                Self::SelectiveColor(SelectiveColor { absolute, ranges })
            }
        })
    }

    fn descriptor(&self) -> Option<(&'static [u8; 4], Descriptor)> {
        let d = Descriptor::new("null");
        Some(match self {
            Self::BrightnessContrast(b) => (
                b"CgEd",
                d.with("Vrsn", Item::Int(1))
                    .with("Brgh", Item::Int(b.brightness))
                    .with("Cntr", Item::Int(b.contrast))
                    .with("means", Item::Int(b.mean))
                    .with("Lab ", Item::Bool(b.lab_only))
                    .with("useLegacy", Item::Bool(b.legacy))
                    .with("Auto", Item::Bool(b.auto)),
            ),
            Self::Vibrance(v) => (b"vibA", d.with("vibrance", Item::Int(v.vibrance)).with("Strt", Item::Int(v.saturation))),
            Self::BlackWhite(b) => (
                b"blwh",
                [("Rd  ", b.reds), ("Yllw", b.yellows), ("Grn ", b.greens), ("Cyn ", b.cyans), ("Bl  ", b.blues), ("Mgnt", b.magentas)]
                    .into_iter()
                    .fold(d, |d, (k, v)| d.with(k, Item::Int(v)))
                    .with("useTint", Item::Bool(b.tint))
                    .with("tintColor", color::to_descriptor(b.tint_color))
                    .with("bwPresetKind", Item::Int(1))
                    .with("blackAndWhitePresetFileName", Item::Text(b.preset.clone())),
            ),
            Self::ColorLookup(c) => {
                let choice = |t: &str, v: &str| Item::Enum(t.into(), v.into());
                let mut d = d
                    .with("lookupType", choice("colorLookupType", &c.kind))
                    .with("Nm  ", Item::Text(c.name.clone()))
                    .with("Dthr", Item::Bool(c.dither));
                if let Some(p) = &c.profile {
                    d = d.with("profile", Item::Raw(p.to_vec()));
                }
                for (key, kind, v) in [
                    ("LUTFormat", "LUTFormatType", &c.format),
                    ("dataOrder", "colorLookupOrder", &c.data_order),
                    ("tableOrder", "colorLookupOrder", &c.table_order),
                ] {
                    if let Some(v) = v {
                        d = d.with(key, choice(kind, v));
                    }
                }
                if let Some(v) = &c.data {
                    d = d.with("LUT3DFileData", Item::Raw(v.to_vec()));
                }
                if let Some(v) = &c.file_name {
                    d = d.with("LUT3DFileName", Item::Text(v.clone()));
                }
                (b"clrL", d)
            }
            _ => return None,
        })
    }

    /// The blocks with the old structure, without a descriptor.
    fn binary(&self) -> Option<(&'static [u8; 4], Vec<u8>)> {
        let mut v = Vec::new();
        let shorts = |v: &mut Vec<u8>, list: &[i16]| list.iter().for_each(|x| Put::i16(v, *x));
        let key: &[u8; 4] = match self {
            Self::BrightnessContrast(b) => {
                // A program that does not know the new block shows no change for new values.
                let old = if b.legacy { (b.brightness, b.contrast) } else { (0, 0) };
                shorts(&mut v, &[old.0 as i16, old.1 as i16, b.mean as i16]);
                v.push(b.lab_only as u8);
                b"brit"
            }
            Self::Levels(l) => {
                l.write(&mut v);
                b"levl"
            }
            Self::Curves(c) => {
                c.write(&mut v);
                b"curv"
            }
            Self::Exposure(e) => {
                Put::u16(&mut v, 1);
                for x in [e.exposure, e.offset, e.gamma] {
                    Put::f32(&mut v, x);
                }
                b"expA"
            }
            Self::HueSaturation(h) => {
                Put::u16(&mut v, 2);
                v.put(&[h.colorize as u8, 0]);
                shorts(&mut v, &h.colorization);
                shorts(&mut v, &h.master);
                for r in &h.ranges {
                    shorts(&mut v, &r.limits);
                    shorts(&mut v, &r.settings);
                }
                b"hue2"
            }
            Self::ColorBalance(c) => {
                for part in [&c.shadows, &c.midtones, &c.highlights] {
                    shorts(&mut v, part);
                }
                v.push(c.preserve_luminosity as u8);
                b"blnc"
            }
            Self::PhotoFilter(f) => {
                Put::u16(&mut v, if f.wide_lab.is_some() { 3 } else { 2 });
                match f.wide_lab {
                    Some(lab) => lab.iter().for_each(|x| Put::i32(&mut v, *x)),
                    None => f.color.write(&mut v),
                }
                Put::u32(&mut v, f.density);
                v.push(f.preserve_luminosity as u8);
                b"phfl"
            }
            Self::ChannelMixer(m) => {
                Put::u16(&mut v, 1);
                Put::u16(&mut v, m.monochrome as u16);
                m.rows.iter().for_each(|row| shorts(&mut v, row));
                b"mixr"
            }
            Self::Invert => b"nvrt",
            Self::Posterize(n) | Self::Threshold(n) => {
                Put::u16(&mut v, *n);
                Put::u16(&mut v, 0);
                if matches!(self, Self::Posterize(_)) { b"post" } else { b"thrs" }
            }
            Self::GradientMap(g) => {
                g.write(&mut v);
                b"grdm"
            }
            Self::SelectiveColor(s) => {
                Put::u16(&mut v, 1);
                Put::u16(&mut v, s.absolute as u16);
                shorts(&mut v, &[0; 4]);
                s.ranges.iter().for_each(|r| shorts(&mut v, r));
                b"selc"
            }
            Self::Vibrance(_) | Self::BlackWhite(_) | Self::ColorLookup(_) => return None,
        };
        Some((key, v))
    }

    /// Writes the blocks of this adjustment. `base` is the adjustment that [`Adjustment::read`]
    /// gives for the same blocks. Values that did not change keep their bytes.
    pub fn write(&self, base: Option<&Self>, blocks: &mut Vec<Block>, wide: bool) -> Result<(), String> {
        let kind = std::mem::discriminant(self);
        let base = base.filter(|b| std::mem::discriminant(*b) == kind);
        if base == Some(self) {
            return Ok(());
        }
        if base.is_none() {
            blocks.retain(|b| !KEYS.contains(&&b.key) && &b.key != b"selc");
        }
        if let Some((key, data)) = self.binary() {
            let old_key = if blocks.block(key).is_none() && blocks.block(b"hue ").is_some() { b"hue " } else { key };
            if base.and_then(Self::binary).is_none_or(|(_, old)| old != data) {
                blocks.set_block(old_key, data, wide);
            }
        }
        if let Some((key, new)) = self.descriptor() {
            // This block has a 2-byte version before the descriptor.
            let head = if key == b"clrL" { 2 } else { 0 };
            let old = base.and_then(Self::descriptor).map(|b| b.1);
            let data = match (old, blocks.block(key)) {
                (Some(old), Some(data)) => {
                    let mut v = data[..head].to_vec();
                    v.extend(descriptor::patch_versioned(&data[head..], &old, &new)?);
                    v
                }
                _ => {
                    let mut v = Vec::new();
                    if head > 0 {
                        Put::u16(&mut v, 1);
                    }
                    new.write_versioned(&mut v);
                    v
                }
            };
            // An old file without this block has the values only in `brit`.
            if key != b"CgEd" || base.is_none() || blocks.block(key).is_some() || !matches!(self, Self::BrightnessContrast(b) if b.legacy) {
                blocks.set_block(key, data, wide);
            }
        }
        Ok(())
    }

    /// The nearest adjustment of the base format. The base format has fewer parameters for
    /// some kinds: one curve, one range of selective color, and no lookup table.
    pub fn to_base(&self) -> AdjustmentParams {
        use AdjustmentParams as A;
        let byte = |v: u16| v.min(255) as u8;
        match self {
            Self::BrightnessContrast(b) => A::BrightnessContrast { brightness: b.brightness.clamp(-255, 255), contrast: b.contrast.clamp(-255, 255) },
            Self::Levels(l) => {
                let r = l.records.first().copied().unwrap_or_default();
                A::Levels {
                    in_black: byte(r.in_black),
                    in_white: byte(r.in_white),
                    gamma_x100: r.gamma_x100.clamp(10, 999),
                    out_black: byte(r.out_black),
                    out_white: byte(r.out_white),
                }
            }
            Self::Curves(c) => c.to_base(),
            Self::Exposure(e) => A::Exposure {
                exposure_x100: (e.exposure.clamp(-20.0, 20.0) * 100.0).round() as i32,
                offset_x1000: (e.offset.clamp(-1.0, 1.0) * 1000.0).round() as i32,
                gamma_x100: (e.gamma.clamp(0.01, 9.99) * 100.0).round() as u16,
            },
            Self::Vibrance(v) => A::Vibrance { vibrance: v.vibrance.clamp(-100, 100), saturation: v.saturation.clamp(-100, 100) },
            Self::HueSaturation(h) => {
                let [hue, saturation, lightness] = if h.colorize { h.colorization } else { h.master }.map(|v| v as i32);
                A::HueSaturation { hue, saturation, lightness, colorize: h.colorize }
            }
            Self::ColorBalance(c) => A::ColorBalance {
                shadows_r: c.shadows[0],
                shadows_g: c.shadows[1],
                shadows_b: c.shadows[2],
                mid_r: c.midtones[0],
                mid_g: c.midtones[1],
                mid_b: c.midtones[2],
                hi_r: c.highlights[0],
                hi_g: c.highlights[1],
                hi_b: c.highlights[2],
            },
            Self::BlackWhite(b) => {
                let v = |v: i32| v.clamp(-200, 300) as i16;
                A::BlackWhite {
                    reds: v(b.reds),
                    yellows: v(b.yellows),
                    greens: v(b.greens),
                    cyans: v(b.cyans),
                    blues: v(b.blues),
                    magentas: v(b.magentas),
                }
            }
            Self::PhotoFilter(f) => {
                let c = f.rgb();
                A::PhotoFilter { color: Rgba8::new(c[0], c[1], c[2], 255), density: (f.density.min(100) * 255 / 100) as u8 }
            }
            Self::ChannelMixer(m) => {
                let row = |i: usize| m.rows.get(i).copied().unwrap_or_default();
                let [r_pct, g_pct, b_pct] = if m.monochrome { [row(0)[0], row(0)[1], row(0)[2]] } else { [row(0)[0], row(1)[1], row(2)[2]] };
                A::ChannelMixer { r_pct, g_pct, b_pct, mono: m.monochrome }
            }
            Self::ColorLookup(_) => A::ColorLookup { warmth: 0, contrast: 0, fade: 0 },
            Self::Invert => A::Invert,
            Self::Posterize(n) => A::Posterize { levels: byte(*n) },
            Self::Threshold(n) => A::Threshold { level: byte(*n) },
            Self::GradientMap(g) => {
                let at = |i: Option<&(u32, u32, FileColor)>, c: [u8; 3]| {
                    let c = i.and_then(|s| s.2.to_rgb()).unwrap_or(c);
                    Rgba8::new(c[0], c[1], c[2], 255)
                };
                let (dark, light) = (at(g.colors.first(), [0; 3]), at(g.colors.last(), [255; 3]));
                if g.reverse { A::GradientMap { dark: light, light: dark } } else { A::GradientMap { dark, light } }
            }
            Self::SelectiveColor(s) => {
                let [cyan, magenta, yellow, black] = s.ranges[NEUTRALS];
                A::SelectiveColor { cyan, magenta, yellow, black }
            }
        }
    }

    /// A complete adjustment for an adjustment of the base format.
    pub fn from_base(params: AdjustmentParams) -> Self {
        use AdjustmentParams as A;
        let empty = match params {
            A::BrightnessContrast { .. } => Self::BrightnessContrast(BrightnessContrast::default()),
            A::Levels { .. } => Self::Levels(Levels { records: vec![LevelsRecord::default(); LEVELS_ALL] }),
            A::Curves { .. } => Self::Curves(Curves::default()),
            A::Exposure { .. } => Self::Exposure(Exposure { exposure: 0.0, offset: 0.0, gamma: 1.0 }),
            A::Vibrance { .. } => Self::Vibrance(Vibrance::default()),
            A::HueSaturation { .. } => Self::HueSaturation(HueSaturation::default()),
            A::ColorBalance { .. } => {
                Self::ColorBalance(ColorBalance { shadows: [0; 3], midtones: [0; 3], highlights: [0; 3], preserve_luminosity: true })
            }
            A::BlackWhite { .. } => Self::BlackWhite(BlackWhite {
                reds: 0,
                yellows: 0,
                greens: 0,
                cyans: 0,
                blues: 0,
                magentas: 0,
                tint: false,
                tint_color: [225, 211, 179],
                preset: String::new(),
            }),
            A::PhotoFilter { .. } => {
                Self::PhotoFilter(PhotoFilter { color: FileColor::default(), wide_lab: None, density: 0, preserve_luminosity: true })
            }
            A::ChannelMixer { mono, .. } => {
                let mut rows = vec![[0i16; 5]; 4];
                for (i, row) in rows.iter_mut().enumerate() {
                    row[i] = 100;
                }
                Self::ChannelMixer(ChannelMixer { monochrome: mono, rows })
            }
            A::Invert => Self::Invert,
            A::Posterize { levels } => Self::Posterize(levels as u16),
            A::Threshold { level } => Self::Threshold(level as u16),
            A::GradientMap { .. } => Self::GradientMap(GradientMap::simple([0; 3], [255; 3])),
            A::SelectiveColor { .. } => Self::SelectiveColor(SelectiveColor { absolute: false, ranges: [[0; 4]; 9] }),
            // The base format has no table. Its 3 values become a table with the same effect.
            A::ColorLookup { .. } => return Self::ColorLookup(ColorLookup::from_function("Color Lookup", params)),
        };
        let mut out = empty;
        out.put_base(params);
        out
    }

    /// Takes the values that are different from [`Adjustment::to_base`] into this adjustment.
    /// All parameters that the base format does not have stay as they are.
    pub fn put_base(&mut self, new: AdjustmentParams) {
        use AdjustmentParams as A;
        let old = self.to_base();
        if old == new {
            return;
        }
        fn set<T: PartialEq + Copy, U>(slot: &mut U, old: T, new: T, value: U) {
            if old != new {
                *slot = value;
            }
        }
        match (&mut *self, old, new) {
            (Self::BrightnessContrast(b), A::BrightnessContrast { brightness: b0, contrast: c0 }, A::BrightnessContrast { brightness, contrast }) => {
                set(&mut b.brightness, b0, brightness, brightness);
                set(&mut b.contrast, c0, contrast, contrast);
            }
            (
                Self::Levels(l),
                A::Levels { in_black: a0, in_white: b0, gamma_x100: c0, out_black: d0, out_white: e0 },
                A::Levels { in_black, in_white, gamma_x100, out_black, out_white },
            ) => {
                if l.records.is_empty() {
                    l.records = vec![LevelsRecord::default(); LEVELS_ALL];
                }
                let r = &mut l.records[0];
                set(&mut r.in_black, a0, in_black, in_black as u16);
                set(&mut r.in_white, b0, in_white, in_white as u16);
                set(&mut r.gamma_x100, c0, gamma_x100, gamma_x100);
                set(&mut r.out_black, d0, out_black, out_black as u16);
                set(&mut r.out_white, e0, out_white, out_white as u16);
            }
            (Self::Curves(c), _, A::Curves { .. }) => c.put_function(new),
            (
                Self::Exposure(e),
                A::Exposure { exposure_x100: a0, offset_x1000: b0, gamma_x100: c0 },
                A::Exposure { exposure_x100, offset_x1000, gamma_x100 },
            ) => {
                set(&mut e.exposure, a0, exposure_x100, exposure_x100 as f32 / 100.0);
                set(&mut e.offset, b0, offset_x1000, offset_x1000 as f32 / 1000.0);
                set(&mut e.gamma, c0, gamma_x100, gamma_x100 as f32 / 100.0);
            }
            (Self::Vibrance(v), _, A::Vibrance { vibrance, saturation }) => *v = Vibrance { vibrance, saturation },
            (Self::HueSaturation(h), _, A::HueSaturation { hue, saturation, lightness, colorize }) => {
                h.colorize = colorize;
                let v = [hue, saturation, lightness].map(|v| v.clamp(-360, 360) as i16);
                *if colorize { &mut h.colorization } else { &mut h.master } = v;
            }
            (Self::ColorBalance(c), _, A::ColorBalance { shadows_r, shadows_g, shadows_b, mid_r, mid_g, mid_b, hi_r, hi_g, hi_b }) => {
                c.shadows = [shadows_r, shadows_g, shadows_b];
                c.midtones = [mid_r, mid_g, mid_b];
                c.highlights = [hi_r, hi_g, hi_b];
            }
            (Self::BlackWhite(b), _, A::BlackWhite { reds, yellows, greens, cyans, blues, magentas }) => {
                (b.reds, b.yellows, b.greens) = (reds as i32, yellows as i32, greens as i32);
                (b.cyans, b.blues, b.magentas) = (cyans as i32, blues as i32, magentas as i32);
            }
            (Self::PhotoFilter(f), A::PhotoFilter { color: c0, density: d0 }, A::PhotoFilter { color, density }) => {
                if color != c0 {
                    (f.color, f.wide_lab) = (FileColor::from_rgb([color.r, color.g, color.b]), None);
                }
                set(&mut f.density, d0, density, (density as u32 * 100 + 127) / 255);
            }
            (Self::ChannelMixer(m), _, A::ChannelMixer { r_pct, g_pct, b_pct, mono }) => {
                m.monochrome = mono;
                if m.rows.len() < 4 {
                    m.rows.resize(4, [0; 5]);
                }
                for (i, v) in [r_pct, g_pct, b_pct].into_iter().enumerate() {
                    m.rows[if mono { 0 } else { i }][i] = v;
                }
            }
            (Self::Posterize(n), _, A::Posterize { levels }) => *n = levels as u16,
            (Self::Threshold(n), _, A::Threshold { level }) => *n = level as u16,
            (Self::GradientMap(g), _, A::GradientMap { dark, light }) => {
                let c = |c: Rgba8| FileColor::from_rgb([c.r, c.g, c.b]);
                let (first, last) = if g.reverse { (light, dark) } else { (dark, light) };
                match &mut g.colors[..] {
                    [a, .., b] => (a.2, b.2) = (c(first), c(last)),
                    _ => g.colors = vec![(0, 50, c(first)), (4096, 50, c(last))],
                }
            }
            (Self::SelectiveColor(s), _, A::SelectiveColor { cyan, magenta, yellow, black }) => {
                s.ranges[NEUTRALS] = [cyan, magenta, yellow, black];
            }
            _ => *self = Self::from_base(new),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::BrightnessContrast(_) => "brightnessContrast",
            Self::Levels(_) => "levels",
            Self::Curves(_) => "curves",
            Self::Exposure(_) => "exposure",
            Self::Vibrance(_) => "vibrance",
            Self::HueSaturation(_) => "hueSaturation",
            Self::ColorBalance(_) => "colorBalance",
            Self::BlackWhite(_) => "blackWhite",
            Self::PhotoFilter(_) => "photoFilter",
            Self::ChannelMixer(_) => "channelMixer",
            Self::ColorLookup(_) => "colorLookup",
            Self::Invert => "invert",
            Self::Posterize(_) => "posterize",
            Self::Threshold(_) => "threshold",
            Self::GradientMap(_) => "gradientMap",
            Self::SelectiveColor(_) => "selectiveColor",
        }
    }
}

/// The index of the neutral colors in [`SelectiveColor::ranges`].
const NEUTRALS: usize = 7;
/// The records in the first part of a levels block, and all records of a block of Photoshop.
const LEVELS_FIRST: usize = 29;
const LEVELS_ALL: usize = 62;

impl Levels {
    fn read(r: &mut Reader) -> Result<Self, String> {
        let v = r.u16()?;
        if v != 2 {
            return Err(format!("version {v} of the block is unknown"));
        }
        let record = |r: &mut Reader| {
            Ok::<_, String>(LevelsRecord { in_black: r.u16()?, in_white: r.u16()?, out_black: r.u16()?, out_white: r.u16()?, gamma_x100: r.u16()? })
        };
        let mut records = Vec::with_capacity(LEVELS_ALL);
        for _ in 0..LEVELS_FIRST {
            records.push(record(r)?);
        }
        if r.remaining() >= 8 && r.take(4)? == b"Lvls" {
            r.u16()?;
            let n = (r.u16()? as usize).saturating_sub(LEVELS_FIRST);
            for _ in 0..n {
                records.push(record(r)?);
            }
        }
        Ok(Self { records })
    }

    fn write(&self, out: &mut Vec<u8>) {
        let n = if self.records.len() <= LEVELS_FIRST { LEVELS_FIRST } else { self.records.len() };
        Put::u16(out, 2);
        for i in 0..n {
            if i == LEVELS_FIRST {
                out.put(b"Lvls");
                Put::u16(out, 3);
                Put::u16(out, n as u16);
            }
            let r = self.records.get(i).copied().unwrap_or_default();
            for v in [r.in_black, r.in_white, r.out_black, r.out_white, r.gamma_x100] {
                Put::u16(out, v);
            }
        }
    }
}

impl Curves {
    fn read(r: &mut Reader) -> Result<Self, String> {
        let is_map = r.flag()?;
        let version = r.u16()?;
        let bits = r.u32()?;
        let channels: Vec<u16> = match version {
            1 => (0..32).filter(|i| bits >> i & 1 == 1).collect(),
            4 => (0..r.count(bits as usize, 2)?.min(64) as u16).collect(),
            v => return Err(format!("version {v} of the block is unknown")),
        };
        let mut out = Self { curves: Vec::new() };
        for channel in channels {
            out.curves.push(Curve::read(r, channel, is_map)?);
        }
        // Newer files repeat the curves with their channel numbers.
        if r.remaining() >= 10 && r.take(4)? == b"Crv " {
            r.u16()?;
            let n = r.u32()? as usize;
            let n = r.count(n, 4)?;
            let mut extra = Vec::new();
            for _ in 0..n.min(64) {
                let channel = r.u16()?;
                extra.push(Curve::read(r, channel, is_map)?);
            }
            for c in extra {
                match out.curves.iter_mut().find(|o| o.channel == c.channel) {
                    Some(o) => *o = c,
                    None => out.curves.push(c),
                }
            }
        }
        Ok(out)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let is_map = self.curves.iter().any(|c| !c.map.is_empty());
        out.push(is_map as u8);
        Put::u16(out, 1);
        let mut first: Vec<&Curve> = self.curves.iter().filter(|c| c.channel < 32).collect();
        first.sort_by_key(|c| c.channel);
        Put::u32(out, first.iter().fold(0, |b, c| b | 1 << c.channel));
        first.iter().for_each(|c| c.write(out, is_map));
        out.put(b"Crv ");
        Put::u16(out, 4);
        Put::u32(out, self.curves.len() as u32);
        for c in &self.curves {
            Put::u16(out, c.channel);
            c.write(out, is_map);
        }
    }

    fn composite(&self) -> Option<&Curve> {
        self.curves.iter().find(|c| c.channel == 0)
    }

    /// Finds the 3 values of the base curve that give the smallest error for the curve of all
    /// channels.
    fn to_base(&self) -> AdjustmentParams {
        let table = self.composite().map(Curve::table);
        let mut m = [[0f64; 4]; 3];
        for v in 0..256 {
            let x = v as f64;
            let inv = 255.0 - x;
            let w = [inv * inv / 65025.0, 4.0 * x * inv / 65025.0, x * x / 65025.0];
            // A clipped value does not show the value of the function.
            let Some(t) = table.map(|t| t[v]).filter(|t| (1..255).contains(t)) else { continue };
            let target = t as f64 - x;
            for i in 0..3 {
                for j in 0..3 {
                    m[i][j] += w[i] * w[j];
                }
                m[i][3] += w[i] * target;
            }
        }
        // The matrix is positive definite, so the elimination needs no pivot search. It is
        // singular only when nearly all values are clipped.
        for i in 0..3 {
            let p = m[i][i];
            if p < 1e-9 {
                m[i] = [0.0; 4];
                continue;
            }
            m[i].iter_mut().for_each(|v| *v /= p);
            for j in 0..3 {
                if j != i {
                    let f = m[j][i];
                    for k in 0..4 {
                        m[j][k] -= f * m[i][k];
                    }
                }
            }
        }
        let params = |v: [i16; 3]| AdjustmentParams::Curves { shadows: v[0], midtones: v[1], highlights: v[2], black_pt: 0, white_pt: 255 };
        let Some(table) = table else { return params([0; 3]) };
        let error = |v: [i16; 3]| -> u32 {
            let level = |i: u8| eval_adjustment_pixel(Rgba8::new(i, i, i, 255), params(v)).r;
            (0..=255u8).map(|i| u32::from(level(i).abs_diff(table[i as usize])).pow(2)).sum()
        };
        // The base format calculates with whole numbers, so values beside this solution can be
        // better.
        let mut best = [0usize, 1, 2].map(|i| m[i][3].round().clamp(-255.0, 255.0) as i16);
        let mut least = error(best);
        for _ in 0..32 {
            let near = (0..6).map(|i| {
                let mut v = best;
                v[i / 2] += if i % 2 == 0 { 1 } else { -1 };
                (error(v), v)
            });
            let Some((e, v)) = near.min().filter(|n| n.0 < least) else { break };
            (least, best) = (e, v);
        }
        params(best)
    }

    /// Replaces the curve of all channels with points of a base curve.
    fn put_function(&mut self, params: AdjustmentParams) {
        let at = |v: u16| eval_adjustment_pixel(Rgba8::new(v as u8, v as u8, v as u8, 255), params).r as u16;
        // The function has a sharp bend where it reaches black or white. So each new point goes to
        // the largest error of the spline. A curve in a file has up to 19 points.
        let mut curve = Curve { channel: 0, points: [0, 128, 255].map(|v| (v, at(v))).to_vec(), map: Vec::new() };
        while curve.points.len() < 19 {
            let table = curve.table();
            let error = |v: &u16| u16::from(table[*v as usize]).abs_diff(at(*v));
            let Some(v) = (0..256).rev().max_by_key(error).filter(|v| error(v) > 1) else { break };
            curve.points.push((v, at(v)));
            curve.points.sort_unstable();
        }
        // A block has points or tables for all curves, so convert the tables to points.
        for c in &mut self.curves {
            if !c.map.is_empty() {
                c.points = (0..=16).map(|i| (i * 255 / 16) as u16).map(|v| (v, c.map[v as usize] as u16)).collect();
                c.map.clear();
            }
        }
        match self.curves.iter_mut().find(|c| c.channel == 0) {
            Some(c) => *c = curve,
            None => self.curves.insert(0, curve),
        }
    }
}

impl Curve {
    fn read(r: &mut Reader, channel: u16, is_map: bool) -> Result<Self, String> {
        let mut c = Self { channel, ..Default::default() };
        if is_map {
            c.map = r.take(256)?.to_vec();
            return Ok(c);
        }
        let n = r.u16()? as usize;
        for _ in 0..r.count(n, 4)? {
            let output = r.u16()?;
            c.points.push((r.u16()?, output));
        }
        Ok(c)
    }

    fn write(&self, out: &mut Vec<u8>, is_map: bool) {
        if is_map {
            out.put(&self.table());
            return;
        }
        Put::u16(out, self.points.len() as u16);
        for (input, output) in &self.points {
            Put::u16(out, *output);
            Put::u16(out, *input);
        }
    }

    /// The output for each input from 0 to 255. Photoshop draws a natural cubic spline through
    /// the points.
    pub fn table(&self) -> [u8; 256] {
        if self.map.len() == 256 {
            let mut t = [0; 256];
            t.copy_from_slice(&self.map);
            return t;
        }
        let mut p: Vec<(f64, f64)> = self.points.iter().map(|p| (p.0 as f64, p.1 as f64)).collect();
        p.sort_by(|a, b| a.0.total_cmp(&b.0));
        p.dedup_by(|a, b| a.0 == b.0);
        let n = p.len();
        if n == 0 {
            return std::array::from_fn(|i| i as u8);
        }
        // Second derivatives of the spline (Thomas algorithm).
        let mut d2 = vec![0.0; n];
        let mut u = vec![0.0; n];
        for i in 1..n.saturating_sub(1) {
            let s = (p[i].0 - p[i - 1].0) / (p[i + 1].0 - p[i - 1].0);
            let q = s * d2[i - 1] + 2.0;
            d2[i] = (s - 1.0) / q;
            let v = (p[i + 1].1 - p[i].1) / (p[i + 1].0 - p[i].0) - (p[i].1 - p[i - 1].1) / (p[i].0 - p[i - 1].0);
            u[i] = (6.0 * v / (p[i + 1].0 - p[i - 1].0) - s * u[i - 1]) / q;
        }
        if n > 1 {
            d2[n - 1] = 0.0;
            for i in (0..n - 1).rev() {
                d2[i] = d2[i] * d2[i + 1] + u[i];
            }
        }
        std::array::from_fn(|i| {
            let x = i as f64;
            let k = p.partition_point(|q| q.0 <= x);
            let y = if k == 0 {
                p[0].1
            } else if k == n {
                p[n - 1].1
            } else {
                let (a, b) = (p[k - 1], p[k]);
                let h = b.0 - a.0;
                let (s, t) = ((b.0 - x) / h, (x - a.0) / h);
                s * a.1 + t * b.1 + ((s * s * s - s) * d2[k - 1] + (t * t * t - t) * d2[k]) * h * h / 6.0
            };
            y.round().clamp(0.0, 255.0) as u8
        })
    }
}

impl PhotoFilter {
    pub fn rgb(&self) -> [u8; 3] {
        match self.wide_lab {
            Some(lab) => color::lab_to_srgb(lab.map(|v| v as f32 / 100.0)).map(color::to_u8),
            None => self.color.to_rgb().unwrap_or([236, 138, 0]),
        }
    }
}

impl ColorLookup {
    /// A table with 17 x 17 x 17 entries for a function of the base format.
    fn from_function(name: &str, params: AdjustmentParams) -> Self {
        const N: usize = 17;
        let mut text = format!("TITLE \"{name}\"\nLUT_3D_SIZE {N}\n");
        let v = |i: usize| (i * 255 / (N - 1)) as u8;
        for i in 0..N * N * N {
            let c = eval_adjustment_pixel(Rgba8::new(v(i % N), v(i / N % N), v(i / N / N), 255), params);
            text.push_str(&format!("{:.6} {:.6} {:.6}\n", c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0));
        }
        let file = format!("{name}.cube");
        Self {
            kind: "3DLUT".into(),
            name: file.clone(),
            dither: true,
            profile: None,
            format: Some("LUTFormatCUBE".into()),
            data_order: Some("rgbOrder".into()),
            table_order: Some("bgrOrder".into()),
            data: Some(text.into_bytes().into()),
            file_name: Some(file),
        }
    }
}

impl GradientMap {
    fn simple(dark: [u8; 3], light: [u8; 3]) -> Self {
        let mut rest = Vec::new();
        for v in [2, 4096, 32, 3] {
            Put::u16(&mut rest, v);
        }
        Put::u32(&mut rest, 0);
        Put::u16(&mut rest, 0);
        Put::u16(&mut rest, 0);
        Put::u32(&mut rest, 2048);
        Put::u16(&mut rest, 3);
        for v in [0, 0, 0, 0, 32768, 32768, 32768, 32768, 0] {
            Put::u16(&mut rest, v);
        }
        Self {
            version: 1,
            reverse: false,
            dither: false,
            method: None,
            name: "Custom".into(),
            colors: vec![(0, 50, FileColor::from_rgb(dark)), (4096, 50, FileColor::from_rgb(light))],
            opacity: vec![(0, 50, 255), (4096, 50, 255)],
            rest: rest.into(),
        }
    }

    fn read(r: &mut Reader) -> Result<Self, String> {
        let version = r.u16()?;
        if version != 1 && version != 3 {
            return Err(format!("version {version} of the block is unknown"));
        }
        let (reverse, dither) = (r.flag()?, r.flag()?);
        let method = if version == 3 { Some(r.array()?) } else { None };
        let name = r.unicode()?;
        let n = r.u16()? as usize;
        let mut colors = Vec::new();
        for _ in 0..r.count(n, 20)? {
            colors.push((r.u32()?, r.u32()?, FileColor::read(r)?));
            r.skip(2)?;
        }
        let n = r.u16()? as usize;
        let mut opacity = Vec::new();
        for _ in 0..r.count(n, 10)? {
            opacity.push((r.u32()?, r.u32()?, r.u16()?));
        }
        Ok(Self { version, reverse, dither, method, name, colors, opacity, rest: r.rest().into() })
    }

    fn write(&self, out: &mut Vec<u8>) {
        Put::u16(out, self.version);
        out.put(&[self.reverse as u8, self.dither as u8]);
        if let Some(m) = &self.method {
            out.put(m);
        }
        out.unicode_z(&self.name);
        Put::u16(out, self.colors.len() as u16);
        for (pos, mid, c) in &self.colors {
            Put::u32(out, *pos);
            Put::u32(out, *mid);
            c.write(out);
            Put::u16(out, 0);
        }
        Put::u16(out, self.opacity.len() as u16);
        for (pos, mid, v) in &self.opacity {
            Put::u32(out, *pos);
            Put::u32(out, *mid);
            Put::u16(out, *v);
        }
        out.put(&self.rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::psd::model::File;
    use crate::studio5::psd::tests::{Random, damage, file};

    fn all() -> Vec<(Vec<Block>, Adjustment)> {
        let f = File::parse(&Blob::from(file("adjust.psd"))).unwrap();
        f.records()[1..]
            .iter()
            .map(|r| {
                let a = Adjustment::read(&r.blocks).unwrap_or_else(|| panic!("{:?}", r.short_name())).unwrap();
                (r.blocks.clone(), a)
            })
            .collect()
    }

    #[test]
    fn each_adjustment_of_a_file_has_its_parameters() {
        let list: Vec<Adjustment> = all().into_iter().map(|a| a.1).collect();
        assert_eq!(list.len(), 16);
        let find = |name: &str| list.iter().find(|a| a.name() == name).unwrap().clone();
        let Adjustment::Levels(l) = find("levels") else { panic!() };
        assert_eq!(l.records.len(), 33);
        assert_eq!(l.records[0], LevelsRecord { in_black: 10, in_white: 240, out_black: 5, out_white: 250, gamma_x100: 120 });
        let Adjustment::Curves(c) = find("curves") else { panic!() };
        assert_eq!(c.curves.iter().map(|c| c.channel).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(c.curves[0].points, [(0, 0), (64, 48), (192, 210), (255, 255)]);
        let Adjustment::BrightnessContrast(b) = find("brightnessContrast") else { panic!() };
        assert_eq!((b.brightness, b.contrast, b.legacy), (20, -10, false));
        let Adjustment::Exposure(e) = find("exposure") else { panic!() };
        assert_eq!((e.exposure, e.offset, e.gamma), (1.5, -0.02, 0.8));
        let Adjustment::HueSaturation(h) = find("hueSaturation") else { panic!() };
        assert_eq!((h.colorization, h.master), ([210, 35, -5], [15, -20, 7]));
        assert_eq!(h.ranges[5], HueRange { limits: [255, 285, 315, 345], settings: [25, -15, 5] });
        let Adjustment::ColorBalance(c) = find("colorBalance") else { panic!() };
        assert_eq!((c.midtones, c.preserve_luminosity), ([40, -50, 60], true));
        let Adjustment::BlackWhite(b) = find("blackWhite") else { panic!() };
        assert_eq!((b.magentas, b.tint, b.tint_color), (80, true, [225, 211, 179]));
        let Adjustment::PhotoFilter(f) = find("photoFilter") else { panic!() };
        assert_eq!((f.rgb(), f.density), ([236, 138, 0], 25));
        let Adjustment::ChannelMixer(m) = find("channelMixer") else { panic!() };
        assert_eq!(m.rows, [[90, 10, 0, 0, 1], [0, 100, 0, 0, 2], [5, 5, 90, 0, -3], [0; 5]]);
        let Adjustment::ColorLookup(c) = find("colorLookup") else { panic!() };
        assert_eq!((c.name.as_str(), c.format.as_deref()), ("Warm.cube", Some("LUTFormatCUBE")));
        assert!(c.data.unwrap().starts_with(b"LUT_3D_SIZE 2"));
        let Adjustment::GradientMap(g) = find("gradientMap") else { panic!() };
        assert_eq!((g.reverse, g.name.as_str(), g.colors.len(), g.rest.len()), (true, "Map", 2, 40));
        let Adjustment::SelectiveColor(s) = find("selectiveColor") else { panic!() };
        assert_eq!((s.absolute, s.ranges[8]), (true, [32, 33, 34, 35]));
        assert_eq!(find("posterize"), Adjustment::Posterize(6));
        assert_eq!(find("threshold"), Adjustment::Threshold(99));
        assert_eq!(find("vibrance"), Adjustment::Vibrance(Vibrance { vibrance: 40, saturation: -15 }));
    }

    #[test]
    fn a_new_block_has_the_same_parameters() {
        for (blocks, a) in all() {
            let json = serde_json::to_string(&a).unwrap();
            assert_eq!(serde_json::from_str::<Adjustment>(&json).unwrap(), a);
            let mut new = Vec::new();
            a.write(None, &mut new, false).unwrap();
            assert_eq!(Adjustment::read(&new).unwrap().unwrap(), a);
            // The writer of the test files is a separate program. Its bytes are equal for all
            // blocks without a descriptor.
            if let Some((key, _)) = a.binary()
                && key != b"brit"
            {
                assert_eq!(new.block(key), blocks.block(key), "{}", a.name());
            }
            let mut same = blocks.clone();
            a.write(Some(&a), &mut same, false).unwrap();
            assert_eq!(same, blocks);
        }
    }

    #[test]
    fn a_change_in_the_base_format_keeps_the_other_parameters() {
        for (mut blocks, a) in all() {
            let base = a.to_base();
            let mut same = a.clone();
            same.put_base(base);
            assert_eq!(same, a, "{}", a.name());
            // `put` then `get` gives the new value.
            use AdjustmentParams as A;
            let new = match base {
                A::Levels { in_white, gamma_x100, out_black, out_white, .. } => {
                    A::Levels { in_black: 33, in_white, gamma_x100, out_black, out_white }
                }
                A::HueSaturation { hue, saturation, colorize, .. } => A::HueSaturation { hue, saturation, lightness: -44, colorize },
                A::BrightnessContrast { brightness, .. } => A::BrightnessContrast { brightness, contrast: 55 },
                A::PhotoFilter { color, .. } => A::PhotoFilter { color, density: 204 },
                A::BlackWhite { yellows, greens, cyans, blues, magentas, .. } => A::BlackWhite { reds: -7, yellows, greens, cyans, blues, magentas },
                _ => continue,
            };
            let mut b = a.clone();
            b.put_base(new);
            assert_eq!(b.to_base(), new);
            b.write(Some(&a), &mut blocks, false).unwrap();
            assert_eq!(Adjustment::read(&blocks).unwrap().unwrap(), b);
            if let (Adjustment::Levels(a), Adjustment::Levels(b)) = (&a, &b) {
                assert_eq!((b.records[0].in_black, &a.records[1..]), (33, &b.records[1..]));
            }
        }
    }

    #[test]
    fn new_adjustments_of_the_base_format_change_to_blocks_and_back() {
        use AdjustmentParams as A;
        let c = |r, g, b| Rgba8::new(r, g, b, 255);
        for p in [
            A::BrightnessContrast { brightness: 12, contrast: -8 },
            A::Levels { in_black: 5, in_white: 250, gamma_x100: 140, out_black: 1, out_white: 254 },
            A::Exposure { exposure_x100: 50, offset_x1000: 10, gamma_x100: 90 },
            A::Vibrance { vibrance: 30, saturation: 5 },
            A::HueSaturation { hue: 20, saturation: 10, lightness: -5, colorize: true },
            A::ColorBalance { shadows_r: 1, shadows_g: 2, shadows_b: 3, mid_r: 4, mid_g: 5, mid_b: 6, hi_r: 7, hi_g: 8, hi_b: 9 },
            A::BlackWhite { reds: 40, yellows: 60, greens: 40, cyans: 60, blues: 20, magentas: 80 },
            A::PhotoFilter { color: c(236, 138, 0), density: 51 },
            A::ChannelMixer { r_pct: 40, g_pct: 40, b_pct: 20, mono: true },
            A::ChannelMixer { r_pct: 90, g_pct: 100, b_pct: 110, mono: false },
            A::Invert,
            A::Posterize { levels: 4 },
            A::Threshold { level: 128 },
            A::GradientMap { dark: c(1, 2, 3), light: c(250, 240, 230) },
            A::SelectiveColor { cyan: 1, magenta: 2, yellow: 3, black: 4 },
        ] {
            let mut blocks = Vec::new();
            Adjustment::from_base(p).write(None, &mut blocks, true).unwrap();
            assert_eq!(Adjustment::read(&blocks).unwrap().unwrap().to_base(), p);
        }
        // The size of a levels block from Photoshop is 632 bytes.
        let mut blocks = Vec::new();
        Adjustment::from_base(A::Levels { in_black: 0, in_white: 255, gamma_x100: 100, out_black: 0, out_white: 255 })
            .write(None, &mut blocks, false)
            .unwrap();
        assert_eq!(blocks.block(b"levl").unwrap().len(), 632);
        // A curve goes through points of the base curve.
        let p = A::Curves { shadows: -20, midtones: 10, highlights: 15, black_pt: 0, white_pt: 255 };
        let Adjustment::Curves(curves) = Adjustment::from_base(p) else { panic!() };
        let table = curves.curves[0].table();
        for v in 0..=255u8 {
            let want = eval_adjustment_pixel(c(v, v, v), p).r;
            assert!(table[v as usize].abs_diff(want) <= 2, "{v}: {} {want}", table[v as usize]);
        }
        let A::Curves { shadows, midtones, highlights, .. } = curves.to_base() else { panic!() };
        assert!((shadows + 20).abs() <= 2 && (midtones - 10).abs() <= 2 && (highlights - 15).abs() <= 2);
    }

    #[test]
    fn damaged_adjustments_are_safe() {
        let mut rng = Random(77);
        for (blocks, _) in all() {
            for (i, b) in blocks.iter().enumerate() {
                let Some(data) = b.raw() else { continue };
                for n in (0..data.len()).step_by(3) {
                    let mut bad = blocks.clone();
                    bad[i].data = crate::studio5::psd::model::BlockData::Raw(data.slice(0..n));
                    if let Some(Ok(a)) = Adjustment::read(&bad) {
                        a.to_base();
                    }
                }
                for _ in 0..if data.is_empty() { 0 } else { 60 } {
                    let mut bad = blocks.clone();
                    bad[i].data = crate::studio5::psd::model::BlockData::Raw(damage(data, &mut rng).into());
                    if let Some(Ok(a)) = Adjustment::read(&bad) {
                        let mut new = a.clone();
                        new.put_base(AdjustmentParams::Invert);
                        new.write(Some(&a), &mut bad, false).unwrap();
                    }
                }
            }
        }
    }
}
