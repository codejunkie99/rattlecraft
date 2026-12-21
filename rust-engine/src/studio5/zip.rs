//! ZIP archives for OpenRaster files and plug-in packages.
//!
//! The reader accepts stored and deflated entries, checks each CRC-32, rejects unsafe entry
//! names, and limits the entry count and the unpacked size.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

pub const MAX_ENTRIES: usize = 10_000;
pub const MAX_UNPACKED: u64 = 4 << 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(data);
    c.sum()
}

/// Writes an archive. An entry with `true` is stored without compression. OpenRaster needs
/// this for the first entry `mimetype`.
pub fn write(entries: &[(&str, &[u8], bool)]) -> Result<Vec<u8>, String> {
    if entries.len() > u16::MAX as usize {
        return Err("Too many files for a ZIP archive".into());
    }
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for &(name, data, stored) in entries {
        let crc = crc32(data);
        let packed = if stored {
            None
        } else {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(data).map_err(|e| e.to_string())?;
            Some(enc.finish().map_err(|e| e.to_string())?).filter(|p| p.len() < data.len())
        };
        let (method, body): (u16, &[u8]) = match &packed {
            Some(p) => (8, p),
            None => (0, data),
        };
        let too_large = || format!("{name} is too large for a ZIP archive");
        let size = u32::try_from(data.len()).map_err(|_| too_large())?;
        let packed_size = u32::try_from(body.len()).map_err(|_| too_large())?;
        let offset = u32::try_from(out.len()).map_err(|_| too_large())?;
        let name_len = u16::try_from(name.len()).map_err(|_| "A file name is too long".to_string())?;
        let mut common = Vec::with_capacity(26);
        common.extend_from_slice(&20u16.to_le_bytes()); // version needed
        common.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
        common.extend_from_slice(&method.to_le_bytes());
        common.extend_from_slice(&0u16.to_le_bytes()); // time: fixed for reproducible files
        common.extend_from_slice(&0x0021u16.to_le_bytes()); // date: 1980-01-01
        common.extend_from_slice(&crc.to_le_bytes());
        common.extend_from_slice(&packed_size.to_le_bytes());
        common.extend_from_slice(&size.to_le_bytes());
        common.extend_from_slice(&name_len.to_le_bytes());
        common.extend_from_slice(&0u16.to_le_bytes()); // extra field
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&common);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(body);
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&common);
        central.extend_from_slice(&[0; 10]); // comment, disk, attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let start = u32::try_from(out.len()).map_err(|_| "The ZIP archive is too large".to_string())?;
    let n = (entries.len() as u16).to_le_bytes();
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&n);
    out.extend_from_slice(&n);
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

/// True if `name` stays inside the directory where a program unpacks the archive.
pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.contains(['\\', '\0', ':'])
        && !name.split('/').any(|part| part == "..")
}

/// Reads all files of an archive. Directories are skipped.
pub fn read(data: &[u8]) -> Result<Vec<ZipEntry>, String> {
    let bad = || "The ZIP archive is damaged".to_string();
    let tail = data.len().saturating_sub(22 + 65_535);
    let end = (tail..data.len().saturating_sub(21))
        .rev()
        .find(|&i| data[i..].starts_with(b"PK\x05\x06"))
        .ok_or("The file is not a ZIP archive")?;
    let count = u16_at(data, end + 10).ok_or_else(bad)? as usize;
    let mut pos = u32_at(data, end + 16).ok_or_else(bad)? as usize;
    if count > MAX_ENTRIES {
        return Err(format!("The ZIP archive has more than {MAX_ENTRIES} files"));
    }
    let mut total = 0u64;
    let mut out = Vec::new();
    for _ in 0..count {
        if data.get(pos..pos.saturating_add(4)) != Some(b"PK\x01\x02") {
            return Err(bad());
        }
        let flags = u16_at(data, pos + 8).ok_or_else(bad)?;
        let method = u16_at(data, pos + 10).ok_or_else(bad)?;
        let crc = u32_at(data, pos + 16).ok_or_else(bad)?;
        let packed_size = u32_at(data, pos + 20).ok_or_else(bad)? as usize;
        let size = u32_at(data, pos + 24).ok_or_else(bad)? as u64;
        let name_len = u16_at(data, pos + 28).ok_or_else(bad)? as usize;
        let extra_len = u16_at(data, pos + 30).ok_or_else(bad)? as usize;
        let comment_len = u16_at(data, pos + 32).ok_or_else(bad)? as usize;
        let local = u32_at(data, pos + 42).ok_or_else(bad)? as usize;
        let name_bytes = data.get(pos + 46..pos + 46 + name_len).ok_or_else(bad)?;
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        pos += 46 + name_len + extra_len + comment_len;
        if name.ends_with('/') {
            continue;
        }
        if !is_safe_name(&name) {
            return Err(format!("The ZIP archive has the unsafe file name {name:?}"));
        }
        if flags & 1 != 0 {
            return Err(format!("{name} is encrypted"));
        }
        total = total.saturating_add(size);
        if total > MAX_UNPACKED {
            return Err("The ZIP archive is too large when unpacked".into());
        }
        if data.get(local..local.saturating_add(4)) != Some(b"PK\x03\x04") {
            return Err(bad());
        }
        let body = local
            + 30
            + u16_at(data, local + 26).ok_or_else(bad)? as usize
            + u16_at(data, local + 28).ok_or_else(bad)? as usize;
        let packed = data.get(body..body.saturating_add(packed_size)).ok_or_else(bad)?;
        let content = match method {
            0 => packed.to_vec(),
            8 => {
                let mut v = Vec::new();
                DeflateDecoder::new(packed).take(size + 1).read_to_end(&mut v).map_err(|e| format!("{name}: {e}"))?;
                v
            }
            m => return Err(format!("{name} uses the unsupported ZIP method {m}")),
        };
        if content.len() as u64 != size || crc32(&content) != crc {
            return Err(format!("{name} is damaged"));
        }
        out.push(ZipEntry { name, data: content });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_keep_names_and_data() {
        let big = vec![7u8; 100_000];
        let zip = write(&[("mimetype", b"image/openraster", true), ("data/höhe.bin", &big, false), ("empty", b"", false)]).unwrap();
        assert!(zip.len() < 2_000);
        let entries = read(&zip).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].data, b"image/openraster");
        assert_eq!((entries[1].name.as_str(), entries[1].data.len()), ("data/höhe.bin", big.len()));
        assert!(entries[2].data.is_empty());
    }

    #[test]
    fn damaged_archives_and_unsafe_names_give_errors() {
        let zip = write(&[("a.txt", b"hello hello hello hello", false), ("b.txt", b"world", true)]).unwrap();
        for n in 0..zip.len() {
            assert!(read(&zip[..n]).is_err(), "prefix of {n} bytes");
        }
        for i in 0..zip.len() {
            let mut z = zip.clone();
            z[i] ^= 0x55;
            let _ = read(&z);
        }
        assert!(read(&write(&[("../evil", b"x", false)]).unwrap()).is_err());
        assert!(read(&write(&[("/abs", b"x", false)]).unwrap()).is_err());
        assert!(!is_safe_name("C:\\x"));
        assert!(is_safe_name("a/..b/c..txt"));
    }
}
