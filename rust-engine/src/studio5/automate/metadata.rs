//! Copies camera data and descriptions from the source file to the output of a batch.
//!
//! JPEG and PNG files can hold EXIF and XMP data. The copy gets the new pixel size and the
//! normal orientation, and it does not keep the old thumbnail.

use crate::session::StudioSession;
use serde_json::json;

const EXIF: &[u8] = b"Exif\0\0";
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const XMP_KEY: &[u8] = b"XML:com.adobe.xmp";

#[derive(Default, Debug, PartialEq)]
struct Meta {
    /// A TIFF block.
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    /// The Photoshop segment of a JPEG file with IPTC data.
    iptc: Option<Vec<u8>>,
}

/// The segments of a JPEG file before the image data: marker and data.
fn segments(b: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    let mut at = 2;
    while b.starts_with(&[0xff, 0xd8]) {
        while b.get(at) == Some(&0xff) && b.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        let (Some(0xff), Some(&marker)) = (b.get(at), b.get(at + 1)) else { break };
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        let Some(len) = b.get(at + 2..at + 4).map(|l| u16::from_be_bytes([l[0], l[1]]) as usize) else { break };
        let Some(data) = b.get(at + 4..at + 2 + len.max(2)) else { break };
        out.push((marker, data));
        at += 2 + len.max(2);
    }
    out
}

fn chunks(b: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    let mut at = 8;
    while b.starts_with(PNG) {
        let Some(head) = b.get(at..at + 8) else { break };
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(data) = at.checked_add(8).and_then(|a| b.get(a..a.checked_add(len)?)) else { break };
        out.push((&head[4..8], data));
        at += 12 + len;
    }
    out
}

fn read(b: &[u8]) -> Meta {
    let mut m = Meta::default();
    for (marker, d) in segments(b) {
        if marker == 0xe1 && d.starts_with(EXIF) && m.exif.is_none() {
            m.exif = Some(d[EXIF.len()..].to_vec());
        } else if marker == 0xe1 && d.starts_with(XMP) && m.xmp.is_none() {
            m.xmp = Some(d[XMP.len()..].to_vec());
        } else if marker == 0xed && d.starts_with(b"Photoshop 3.0\0") && m.iptc.is_none() {
            m.iptc = Some(d.to_vec());
        }
    }
    for (kind, d) in chunks(b) {
        if kind == b"eXIf" && m.exif.is_none() {
            m.exif = Some(d.to_vec());
        } else if kind == b"iTXt" && d.starts_with(XMP_KEY) && m.xmp.is_none() {
            // Key, 0, compression flag, method, language, 0, translated key, 0, text.
            let rest = &d[XMP_KEY.len()..];
            if rest.get(1) == Some(&0) {
                let mut parts = rest.get(3..).unwrap_or_default().splitn(3, |c| *c == 0);
                m.xmp = parts.nth(2).map(<[u8]>::to_vec);
            }
        }
    }
    m
}

/// Reads and changes the numbers of a TIFF block.
struct Tiff<'a> {
    b: &'a mut Vec<u8>,
    little: bool,
}

impl<'a> Tiff<'a> {
    fn new(b: &'a mut Vec<u8>) -> Option<Self> {
        let little = match b.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Self { b, little })
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let v = self.b.get(at..at.checked_add(2)?)?;
        Some(if self.little { u16::from_le_bytes([v[0], v[1]]) } else { u16::from_be_bytes([v[0], v[1]]) })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let v = self.b.get(at..at.checked_add(4)?)?;
        let v = [v[0], v[1], v[2], v[3]];
        Some(if self.little { u32::from_le_bytes(v) } else { u32::from_be_bytes(v) })
    }

    fn put(&mut self, at: usize, bytes: &[u8]) {
        if let Some(t) = self.b.get_mut(at..at + bytes.len()) {
            t.copy_from_slice(bytes);
        }
    }

    /// The place of an entry with this tag: type at +2, count at +4, value at +8.
    fn find(&self, ifd: usize, tag: u16) -> Option<usize> {
        let n = self.u16(ifd)? as usize;
        (0..n).map(|i| ifd + 2 + i * 12).find(|at| self.u16(*at) == Some(tag))
    }

    fn value(&self, entry: usize) -> Option<u32> {
        match self.u16(entry + 2)? {
            3 => self.u16(entry + 8).map(u32::from),
            4 | 13 => self.u32(entry + 8),
            _ => None,
        }
    }

    fn set(&mut self, entry: usize, v: u32) {
        let short = self.u16(entry + 2) == Some(3);
        let little = self.little;
        if short {
            let v = v.min(65535) as u16;
            self.put(entry + 8, &if little { v.to_le_bytes() } else { v.to_be_bytes() });
        } else {
            self.put(entry + 8, &if little { v.to_le_bytes() } else { v.to_be_bytes() });
        }
    }
}

/// The orientation of the camera, 1 to 8. A file without this data has 1.
pub fn orientation(file: &[u8]) -> u32 {
    let mut exif = read(file).exif.unwrap_or_default();
    let find = || {
        let t = Tiff::new(&mut exif)?;
        let ifd = t.u32(4)? as usize;
        t.value(t.find(ifd, 0x0112)?)
    };
    let mut find = find;
    find().filter(|v| (1..=8).contains(v)).unwrap_or(1)
}

/// True when the open function of this build already turns the pixels.
fn opener_turns() -> bool {
    static TURNS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        // A picture with a black left half and the orientation 3, which is half a turn.
        let img = image::RgbImage::from_fn(32, 16, |x, _| image::Rgb(if x < 16 { [0; 3] } else { [255; 3] }));
        let mut out = std::io::Cursor::new(Vec::new());
        if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95).encode_image(&img).is_err() {
            return false;
        }
        let mut tiff = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x03\0\0\0\0\0\0".to_vec();
        let mut segment = vec![0xff, 0xe1];
        segment.extend(((2 + EXIF.len() + tiff.len()) as u16).to_be_bytes());
        segment.extend(EXIF);
        segment.append(&mut tiff);
        let mut bytes = out.into_inner();
        bytes.splice(2..2, segment);
        let mut s = StudioSession::new_blank("probe", 1, 1, crate::rt_core::color::Rgba8::transparent());
        s.open_bytes("probe.jpg", &bytes, None).is_ok() && s.composite_output().get_pixel(2, 8).r > 128
    });
    *TURNS
}

/// Turns the document so that the camera orientation becomes the normal one.
pub fn turn_upright(s: &mut StudioSession, file: &[u8]) -> Result<(), String> {
    if opener_turns() {
        return Ok(());
    }
    let steps: &[&str] = match orientation(file) {
        2 => &["flipHorizontal"],
        3 => &["180"],
        4 => &["180", "flipHorizontal"],
        5 => &["90CW", "flipHorizontal"],
        6 => &["90CW"],
        7 => &["90CCW", "flipHorizontal"],
        8 => &["90CCW"],
        _ => &[],
    };
    for id in steps {
        s.dispatch(&format!("image.imageRotation.{id}"), &json!({}))?;
    }
    s.past.clear();
    s.history_labels.truncate(1);
    s.dirty = false;
    Ok(())
}

fn prepare(meta: &mut Meta, w: u32, h: u32, upright: bool) {
    if let Some(exif) = &mut meta.exif {
        let valid = (|| {
            let mut t = Tiff::new(exif)?;
            let ifd = t.u32(4)? as usize;
            let n = t.u16(ifd)? as usize;
            if upright {
                if let Some(e) = t.find(ifd, 0x0112) {
                    t.set(e, 1);
                }
            }
            for (tag, v) in [(0x0100, w), (0x0101, h)] {
                if let Some(e) = t.find(ifd, tag) {
                    t.set(e, v);
                }
            }
            if let Some(sub) = t.find(ifd, 0x8769).and_then(|e| t.value(e)) {
                for (tag, v) in [(0xa002, w), (0xa003, h)] {
                    if let Some(e) = t.find(sub as usize, tag) {
                        t.set(e, v);
                    }
                }
            }
            // Without the link to the second directory, the old thumbnail is not there.
            t.put(ifd + 2 + n * 12, &[0; 4]);
            Some(())
        })();
        if valid.is_none() {
            meta.exif = None;
        }
    }
    if upright {
        if let Some(text) = meta.xmp.as_ref().and_then(|x| String::from_utf8(x.clone()).ok()) {
            let mut text = text;
            for n in 2..=8 {
                text = text
                    .replace(&format!("tiff:Orientation=\"{n}\""), "tiff:Orientation=\"1\"")
                    .replace(&format!("<tiff:Orientation>{n}<"), "<tiff:Orientation>1<");
            }
            meta.xmp = Some(text.into_bytes());
        }
    }
}

fn crc(data: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(data);
    c.sum()
}

/// Adds the data of `source` to an encoded file. An output that already has the data stays.
pub fn carry(source: &[u8], out: Vec<u8>, ext: &str, w: u32, h: u32, upright: bool) -> (Vec<u8>, Vec<String>) {
    let mut meta = read(source);
    if meta == Meta::default() {
        return (out, Vec::new());
    }
    prepare(&mut meta, w, h, upright);
    let has = read(&out);
    let mut notes = Vec::new();
    match ext {
        "jpg" if out.starts_with(&[0xff, 0xd8]) => {
            let mut add = Vec::new();
            let mut segment = |marker: u8, head: &[u8], data: &[u8]| {
                let len = head.len() + data.len() + 2;
                if len > 65535 {
                    notes.push("A block of metadata is too large for a JPEG file".to_string());
                    return;
                }
                add.extend([0xff, marker]);
                add.extend((len as u16).to_be_bytes());
                add.extend(head);
                add.extend(data);
            };
            if let (Some(d), None) = (&meta.exif, &has.exif) {
                segment(0xe1, EXIF, d);
            }
            if let (Some(d), None) = (&meta.xmp, &has.xmp) {
                segment(0xe1, XMP, d);
            }
            if let (Some(d), None) = (&meta.iptc, &has.iptc) {
                segment(0xed, &[], d);
            }
            // The JFIF segment stays the first one.
            let at =
                if out.get(2..4) == Some(&[0xff, 0xe0]) { out.get(4..6).map_or(2, |l| 4 + u16::from_be_bytes([l[0], l[1]]) as usize) } else { 2 };
            let mut out = out;
            if at <= out.len() {
                out.splice(at..at, add);
            }
            (out, notes)
        }
        "png" if out.starts_with(PNG) && out.len() > 33 => {
            let mut add = Vec::new();
            let mut chunk = |kind: &[u8; 4], data: &[u8]| {
                add.extend((data.len() as u32).to_be_bytes());
                let mut body = kind.to_vec();
                body.extend(data);
                add.extend(&body);
                add.extend(crc(&body).to_be_bytes());
            };
            if let (Some(d), None) = (&meta.exif, &has.exif) {
                chunk(b"eXIf", d);
            }
            if let (Some(d), None) = (&meta.xmp, &has.xmp) {
                let mut data = XMP_KEY.to_vec();
                data.extend([0, 0, 0, 0, 0]);
                data.extend(d);
                chunk(b"iTXt", &data);
            }
            // The chunks go after the header chunk.
            let mut out = out;
            out.splice(33..33, add);
            (out, notes)
        }
        _ => (out, vec![format!("The metadata of the source was not copied, because this function writes only JPEG and PNG metadata, not {ext}")]),
    }
}
