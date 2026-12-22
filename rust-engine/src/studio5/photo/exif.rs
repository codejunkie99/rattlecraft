//! The exposure data of photo files: Exif in JPEG and TIFF files.

/// The values that the photo commands use. A value of `None` is not in the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exif {
    /// Exposure time in seconds.
    pub time: Option<f64>,
    pub aperture: Option<f64>,
    pub iso: Option<f64>,
    /// Focal length in millimeters, and the same angle of view for a 35 mm camera.
    pub focal: Option<f64>,
    pub focal_35: Option<f64>,
    pub orientation: u16,
    pub camera: String,
}

impl Exif {
    /// Light that the exposure collects, relative to 1 second at f/1 and ISO 100.
    pub fn exposure(&self) -> Option<f64> {
        let t = self.time?;
        let n = self.aperture.unwrap_or(1.0);
        Some(t / (n * n) * self.iso.unwrap_or(100.0) / 100.0)
    }

    /// Focal length relative to the half diagonal of the image.
    pub fn relative_focal(&self) -> Option<f64> {
        self.focal_35.filter(|f| (5.0..3000.0).contains(f)).map(|f| f / 21.633)
    }
}

/// Reads the Exif data. A file without Exif data or with damaged data gives empty values.
pub fn read_exif(bytes: &[u8]) -> Exif {
    let mut out = Exif::default();
    let tiff = if bytes.starts_with(&[0xFF, 0xD8]) { jpeg_exif(bytes) } else { Some(bytes) };
    if let Some(t) = tiff {
        let _ = read_tiff(t, &mut out);
    }
    out
}

fn jpeg_exif(b: &[u8]) -> Option<&[u8]> {
    let mut p = 2;
    while p + 4 <= b.len() && b[p] == 0xFF {
        let len = u16::from_be_bytes([b[p + 2], b[p + 3]]) as usize;
        let body = b.get(p + 4..(p + 2).checked_add(len)?)?;
        if b[p + 1] == 0xE1 && body.starts_with(b"Exif\0\0") {
            return Some(&body[6..]);
        }
        if b[p + 1] == 0xDA {
            return None;
        }
        p += 2 + len;
    }
    None
}

fn read_tiff(b: &[u8], out: &mut Exif) -> Option<()> {
    let little = match b.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at =
        |p: usize| b.get(p..p.checked_add(2)?).map(|v| if little { u16::from_le_bytes([v[0], v[1]]) } else { u16::from_be_bytes([v[0], v[1]]) });
    let u32_at = |p: usize| {
        b.get(p..p.checked_add(4)?).map(|v| {
            let v = [v[0], v[1], v[2], v[3]];
            if little { u32::from_le_bytes(v) } else { u32::from_be_bytes(v) }
        })
    };
    let rational = |p: usize| {
        let (n, d) = (u32_at(p)?, u32_at(p + 4)?);
        (d != 0).then(|| n as f64 / d as f64)
    };
    let mut todo = vec![u32_at(4)? as usize];
    let mut done = 0;
    while let Some(ifd) = todo.pop() {
        done += 1;
        // A damaged file can link its directories in a circle.
        if done > 8 {
            break;
        }
        let n = u16_at(ifd)? as usize;
        for i in 0..n {
            let e = ifd + 2 + i * 12;
            let (tag, kind, count, value) = (u16_at(e)?, u16_at(e + 2)?, u32_at(e + 4)? as usize, u32_at(e + 8)? as usize);
            let number = || match kind {
                3 => u16_at(e + 8).map(|v| v as f64),
                4 => Some(value as f64),
                5 => rational(value),
                _ => None,
            };
            let good = |v: Option<f64>| v.filter(|v| v.is_finite() && *v > 0.0);
            match tag {
                0x0112 => out.orientation = u16_at(e + 8)?,
                0x0110 if kind == 2 => {
                    if let Some(s) = b.get(value..value.saturating_add(count.min(64))) {
                        out.camera = String::from_utf8_lossy(s).trim_end_matches('\0').trim().to_string();
                    }
                }
                0x8769 => todo.push(value),
                0x829A => out.time = good(number()),
                0x829D => out.aperture = good(number()),
                0x8827 => out.iso = good(number()),
                0x920A => out.focal = good(number()),
                0xA405 => out.focal_35 = good(number()),
                _ => {}
            }
        }
    }
    Some(())
}

/// Writes a small Exif block for tests.
#[cfg(test)]
pub fn exif_block(time: (u32, u32), aperture: (u32, u32), iso: u16) -> Vec<u8> {
    let mut b = b"II*\0\x08\0\0\0".to_vec();
    let entry = |b: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32| {
        b.extend(tag.to_le_bytes());
        b.extend(kind.to_le_bytes());
        b.extend(count.to_le_bytes());
        b.extend(value.to_le_bytes());
    };
    b.extend(1u16.to_le_bytes());
    entry(&mut b, 0x8769, 4, 1, 26);
    b.extend([0; 4]);
    b.extend(3u16.to_le_bytes());
    entry(&mut b, 0x829A, 5, 1, 68);
    entry(&mut b, 0x829D, 5, 1, 76);
    entry(&mut b, 0x8827, 3, 1, iso as u32);
    b.extend([0; 4]);
    for v in [time.0, time.1, aperture.0, aperture.1] {
        b.extend(v.to_le_bytes());
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_data_comes_from_tiff_and_jpeg_files() {
        let t = exif_block((1, 125), (28, 10), 400);
        let e = read_exif(&t);
        assert_eq!((e.time, e.aperture, e.iso), (Some(0.008), Some(2.8), Some(400.0)));
        assert!((e.exposure().unwrap() - 0.008 / 7.84 * 4.0).abs() < 1e-9);
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE1];
        j.extend(((t.len() + 8) as u16).to_be_bytes());
        j.extend(b"Exif\0\0");
        j.extend(&t);
        assert_eq!(read_exif(&j), e);
        // Damaged files give no panic.
        for i in 0..j.len() {
            read_exif(&j[..i]);
            let mut c = j.clone();
            c[i] ^= 0xFF;
            read_exif(&c);
        }
        assert_eq!(read_exif(b""), Exif::default());
    }
}
