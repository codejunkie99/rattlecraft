//! Writer for ICC profiles of the versions 2.4 and 4.3.
//!
//! The same input always gives the same bytes: the date in the header is fixed.

use super::curve::{Curve, Param};
use super::icc::{Class, Intent, Sig, Space, profile_id};
use super::spaces::{D50, IDENTITY, Mat3, Vec3, bradford, mat_mul, rgb_to_xyz_matrix};

/// Version 4 has exact curves and a clear definition of white. Some old programs read only
/// version 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Version {
    V2,
    V4,
}

const COPYRIGHT: &str = "No copyright. Use freely.";
/// D50 as the header and the tags store it. The columns of each matrix add up to these numbers,
/// so that equal RGB values are exactly neutral.
const D50_FIXED: [i32; 3] = [63190, 65536, 54061];

/// The tags of one profile.
pub struct Writer {
    version: Version,
    class: Class,
    space: Space,
    pcs: Space,
    intent: Intent,
    tags: Vec<(Sig, Vec<u8>)>,
}

impl Writer {
    pub fn new(version: Version, class: Class, space: Space, pcs: Space, name: &str) -> Writer {
        let mut w = Writer { version, class, space, pcs, intent: Intent::Perceptual, tags: Vec::new() };
        w.tag(b"desc", w.long_text(name, b"desc"));
        w.tag(b"cprt", w.long_text(COPYRIGHT, b"text"));
        w
    }

    pub fn tag(&mut self, sig: &Sig, data: Vec<u8>) {
        self.tags.push((*sig, data));
    }

    /// Version 4 stores each text as `mluc`. Version 2 uses `desc` or `text`.
    fn long_text(&self, text: &str, old: &Sig) -> Vec<u8> {
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        if self.version == Version::V4 {
            let mut out = start(b"mluc");
            for v in [1, 12, u32::from_be_bytes(*b"enUS"), utf16.len() as u32, 28] {
                out.extend(v.to_be_bytes());
            }
            out.extend(utf16);
            return out;
        }
        let ascii: Vec<u8> = text.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).chain([0]).collect();
        let mut out = start(old);
        if old == b"text" {
            out.extend(ascii);
            return out;
        }
        out.extend((ascii.len() as u32).to_be_bytes());
        out.extend(ascii);
        out.extend([0; 4]);
        if text.is_ascii() {
            out.extend([0; 4]);
        } else {
            out.extend((utf16.len() as u32 / 2 + 1).to_be_bytes());
            out.extend(utf16);
            out.extend([0; 2]);
        }
        // The Macintosh text is empty, but its 67 bytes are always present.
        out.extend([0; 2 + 1 + 67]);
        out
    }

    /// The complete file. Tags with equal data share it.
    pub fn finish(&self) -> Vec<u8> {
        let mut out = vec![0u8; 128];
        let mut put = |at: usize, v: &[u8]| out[at..at + v.len()].copy_from_slice(v);
        put(8, if self.version == Version::V4 { &[4, 0x30] } else { &[2, 0x40] });
        put(12, &self.class.sig());
        put(16, &self.space.sig());
        put(20, &self.pcs.sig());
        // 2026-01-01 00:00:00
        put(24, &[0x07, 0xea, 0, 1, 0, 1]);
        put(36, b"acsp");
        put(64, &(self.intent.index() as u32).to_be_bytes());
        for (i, v) in D50_FIXED.iter().enumerate() {
            put(68 + 4 * i, &v.to_be_bytes());
        }
        out.extend((self.tags.len() as u32).to_be_bytes());
        let mut at = 132 + 12 * self.tags.len();
        let mut body: Vec<u8> = Vec::new();
        let mut placed: Vec<(usize, usize)> = Vec::new();
        for (i, (sig, data)) in self.tags.iter().enumerate() {
            let same = self.tags[..i].iter().position(|t| t.1 == *data);
            let place = same.map(|k| placed[k]).unwrap_or_else(|| {
                let place = (at, data.len());
                body.extend(data);
                body.resize(body.len().next_multiple_of(4), 0);
                at = 132 + 12 * self.tags.len() + body.len();
                place
            });
            placed.push(place);
            out.extend(sig);
            out.extend((place.0 as u32).to_be_bytes());
            out.extend((place.1 as u32).to_be_bytes());
        }
        out.extend(body);
        let size = out.len() as u32;
        out[..4].copy_from_slice(&size.to_be_bytes());
        if self.version == Version::V4 {
            let id = profile_id(&out);
            out[84..100].copy_from_slice(&id);
        }
        out
    }
}

fn start(sig: &Sig) -> Vec<u8> {
    let mut out = sig.to_vec();
    out.extend([0; 4]);
    out
}

fn fixed(v: f64) -> i32 {
    // The cast saturates, and NaN gives 0.
    (v * 65536.0).round() as i32
}

/// Data of the type `XYZ `.
pub fn xyz(v: Vec3) -> Vec<u8> {
    xyz_fixed(v.map(fixed))
}

fn xyz_fixed(v: [i32; 3]) -> Vec<u8> {
    let mut out = start(b"XYZ ");
    v.iter().for_each(|v| out.extend(v.to_be_bytes()));
    out
}

/// Data of the type `sf32` for the tag `chad`.
fn matrix(m: &Mat3) -> Vec<u8> {
    let mut out = start(b"sf32");
    m.iter().flatten().for_each(|v| out.extend(fixed(*v).to_be_bytes()));
    out
}

fn u16_of(v: f64) -> u16 {
    (v * 65535.0).round().clamp(0.0, 65535.0) as u16
}

/// Data of the type `para` or `curv`. Version 2 has no formulas, so it gets a table.
pub fn curve(c: &Curve, version: Version) -> Vec<u8> {
    let table = |n: u32, values: &mut dyn Iterator<Item = u16>| {
        let mut out = start(b"curv");
        out.extend(n.to_be_bytes());
        values.for_each(|v| out.extend(v.to_be_bytes()));
        out
    };
    let pure = Param { g: 1.0, a: 1.0, b: 0.0, c: 0.0, d: 0.0, e: 0.0, f: 0.0 };
    match c {
        Curve::Linear => table(0, &mut std::iter::empty()),
        Curve::Param(p) if version == Version::V4 => {
            let all = [p.g, p.a, p.b, p.c, p.d, p.e, p.f];
            let (kind, n) = if (Param { g: 1.0, ..*p }) == pure {
                (0u16, 1)
            } else if p.e == 0.0 && p.f == 0.0 {
                (3, 5)
            } else {
                (4, 7)
            };
            let mut out = start(b"para");
            out.extend(kind.to_be_bytes());
            out.extend([0; 2]);
            all[..n].iter().for_each(|v| out.extend(fixed(*v).to_be_bytes()));
            out
        }
        // One value is a gamma with 8 fraction bits.
        Curve::Param(p) if (Param { g: 1.0, ..*p }) == pure && (p.g * 256.0).fract() == 0.0 && p.g < 256.0 => {
            table(1, &mut [(p.g * 256.0) as u16].into_iter())
        }
        Curve::Table(t) => table(t.len() as u32, &mut t.iter().map(|v| u16_of(*v as f64))),
        _ => table(1024, &mut (0..1024).map(|i| u16_of(c.eval(i as f64 / 1023.0)))),
    }
}

/// A table of the type `mft2`: curves, grid, curves. All values are in 0..1.
pub struct Table16<'a> {
    pub inputs: usize,
    pub outputs: usize,
    pub nodes: usize,
    /// `inputs` curves with the same number of samples, one after the other.
    pub input_curves: &'a [f32],
    /// The last input changes fastest.
    pub grid: &'a [f32],
    pub output_curves: &'a [f32],
}

impl Table16<'_> {
    pub fn data(&self) -> Vec<u8> {
        let mut out = start(b"mft2");
        out.extend([self.inputs as u8, self.outputs as u8, self.nodes as u8, 0]);
        IDENTITY.iter().flatten().for_each(|v| out.extend(fixed(*v).to_be_bytes()));
        out.extend(((self.input_curves.len() / self.inputs) as u16).to_be_bytes());
        out.extend(((self.output_curves.len() / self.outputs) as u16).to_be_bytes());
        for v in self.input_curves.iter().chain(self.grid).chain(self.output_curves) {
            out.extend(u16_of(*v as f64).to_be_bytes());
        }
        out
    }
}

/// The matrix from linear RGB to the connection space with the exact numbers that the file holds.
fn colorants(primaries: [[f64; 2]; 3], white: Vec3) -> Option<[[i32; 3]; 3]> {
    let m = mat_mul(&bradford(white, D50), &rgb_to_xyz_matrix(primaries, white)?);
    let mut out = m.map(|row| row.map(fixed));
    for (row, want) in out.iter_mut().zip(D50_FIXED) {
        let error = want.checked_sub(row.iter().try_fold(0i32, |s, v| s.checked_add(*v))?)?;
        if error.abs() > 16 {
            return None;
        }
        let largest = (0..3).max_by_key(|&i| row[i])?;
        row[largest] += error;
    }
    Some(out)
}

/// A profile with three primaries and one curve for all channels. Returns `None` when the
/// primaries do not make a triangle.
pub fn rgb_profile(version: Version, name: &str, primaries: [[f64; 2]; 3], white: Vec3, trc: &Curve) -> Option<Vec<u8>> {
    let m = colorants(primaries, white)?;
    let mut w = Writer::new(version, Class::Display, Space::Rgb, Space::Xyz, name);
    if version == Version::V4 {
        w.tag(b"wtpt", xyz_fixed(D50_FIXED));
        w.tag(b"chad", matrix(&bradford(white, D50)));
    } else {
        w.tag(b"wtpt", xyz(white));
    }
    for (c, sig) in [b"rXYZ", b"gXYZ", b"bXYZ"].into_iter().enumerate() {
        w.tag(sig, xyz_fixed([m[0][c], m[1][c], m[2][c]]));
    }
    for sig in [b"rTRC", b"gTRC", b"bTRC"] {
        w.tag(sig, curve(trc, version));
    }
    Some(w.finish())
}

/// A profile with one curve from gray to luminance.
pub fn gray_profile(version: Version, class: Class, name: &str, trc: &Curve) -> Vec<u8> {
    let mut w = Writer::new(version, class, Space::Gray, Space::Xyz, name);
    w.tag(b"wtpt", xyz_fixed(D50_FIXED));
    w.tag(b"kTRC", curve(trc, version));
    w.finish()
}

/// A profile for colors that are Lab values already.
pub fn lab_profile(version: Version, name: &str) -> Vec<u8> {
    let mut w = Writer::new(version, Class::ColorSpace, Space::Lab, Space::Lab, name);
    w.tag(b"wtpt", xyz_fixed(D50_FIXED));
    if version == Version::V4 {
        for (sig, kind) in [(b"A2B0", b"mAB "), (b"B2A0", b"mBA ")] {
            let mut t = start(kind);
            t.extend([3, 3, 0, 0]);
            // Only the B curves are present.
            t.extend(32u32.to_be_bytes());
            t.extend([0; 16]);
            for _ in 0..3 {
                t.extend(curve(&Curve::Linear, version));
            }
            w.tag(sig, t);
        }
    } else {
        let ramp: Vec<f32> = [0.0, 1.0].repeat(3);
        let grid: Vec<f32> = (0..8).flat_map(|i| [i >> 2 & 1, i >> 1 & 1, i & 1]).map(|v| v as f32).collect();
        let t = Table16 { inputs: 3, outputs: 3, nodes: 2, input_curves: &ramp, grid: &grid, output_curves: &ramp }.data();
        w.tag(b"A2B0", t.clone());
        w.tag(b"B2A0", t);
    }
    w.finish()
}

/// An RGB profile with the curve of a gray profile, for gray pixels in an RGB file.
pub fn gray_as_rgb(name: &str, trc: &Curve) -> Option<Vec<u8>> {
    const SRGB: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
    rgb_profile(Version::V4, name, SRGB, super::spaces::D65, trc)
}
