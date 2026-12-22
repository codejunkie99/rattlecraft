//! The MP4 file for one H.264 stream. The index comes before the pictures, so a player on the
//! web can start before it has the complete file.

use super::Stream;

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size: usize = parts.iter().map(|p| p.len()).sum::<usize>() + 8;
    let mut out = (size as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

fn be(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

const MATRIX: [u32; 9] = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];

/// The settings of the decoder for the box `avcC`.
pub fn decoder_settings(s: &Stream) -> Vec<u8> {
    let mut out = vec![1];
    out.extend_from_slice(&s.sps[1..4]);
    out.extend([0xff, 0xe1]);
    out.extend((s.sps.len() as u16).to_be_bytes());
    out.extend_from_slice(&s.sps);
    out.push(1);
    out.extend((s.pps.len() as u16).to_be_bytes());
    out.extend_from_slice(&s.pps);
    atom(b"avcC", &[&out])
}

/// Writes the file. The times are exact for each frame rate.
pub fn write(s: &Stream) -> Result<Vec<u8>, String> {
    let n = s.frames.len() as u32;
    // Some players do not like a small time scale.
    let k = 10_000u32.div_ceil(s.rate.0.max(1));
    let (scale, step) = (s.rate.0.checked_mul(k), s.rate.1.checked_mul(k));
    let (Some(scale), Some(step), Some(length)) = (scale, step, step.and_then(|d| d.checked_mul(n))) else {
        return Err("The frame rate has too many digits for an MP4 file".into());
    };
    let ftyp = atom(b"ftyp", &[b"isom", &be(&[0x200]), b"isomiso2avc1mp41"]);
    let bytes: u64 = s.frames.iter().map(|f| f.len() as u64).sum();
    let large = bytes > 0xf000_0000;
    let half = |v: u32| (v as u16).to_be_bytes();
    let mut entry = be(&[0, 1, 0, 0, 0, 0]);
    entry.extend(half(s.width));
    entry.extend(half(s.height));
    entry.extend(be(&[72 << 16, 72 << 16, 0]));
    entry.extend(half(1));
    entry.extend([0; 32]);
    entry.extend(half(24));
    entry.extend([0xff, 0xff]);
    let colors = atom(b"colr", &[b"nclx", &[0, 1, 0, 1, 0, 1, 0]]);
    let entry = atom(b"avc1", &[&entry, &decoder_settings(s), &colors, &atom(b"pasp", &[&be(&[1, 1])])]);
    let list = |kind: &[u8; 4], count: u32, values: &[u32]| atom(kind, &[&be(&[0, count]), &be(values)]);
    let sizes: Vec<u32> = s.frames.iter().map(|f| f.len() as u32).collect();
    let keys: Vec<u32> = s.keys.iter().map(|k| k + 1).collect();
    let index = |start: u64| {
        let mut at = start;
        let places: Vec<u64> = sizes
            .iter()
            .map(|v| {
                at += *v as u64;
                at - *v as u64
            })
            .collect();
        let places = if large {
            atom(b"co64", &[&be(&[0, n]), &places.iter().flat_map(|p| p.to_be_bytes()).collect::<Vec<u8>>()])
        } else {
            list(b"stco", n, &places.iter().map(|p| *p as u32).collect::<Vec<u32>>())
        };
        let stbl = atom(
            b"stbl",
            &[
                &atom(b"stsd", &[&be(&[0, 1]), &entry]),
                &list(b"stts", 1, &[n, step]),
                &list(b"stss", keys.len() as u32, &keys),
                &list(b"stsc", 1, &[1, 1, 1]),
                &atom(b"stsz", &[&be(&[0, 0, n]), &be(&sizes)]),
                &places,
            ],
        );
        let dinf = atom(b"dinf", &[&atom(b"dref", &[&be(&[0, 1]), &atom(b"url ", &[&be(&[1])])])]);
        let minf = atom(b"minf", &[&atom(b"vmhd", &[&be(&[1, 0, 0])]), &dinf, &stbl]);
        let hdlr = atom(b"hdlr", &[&be(&[0, 0]), b"vide", &be(&[0, 0, 0]), b"Video\0"]);
        // The language code 0x55c4 means "not known".
        let mdia = atom(b"mdia", &[&atom(b"mdhd", &[&be(&[0, 0, 0, scale, length, 0x55c4 << 16])]), &hdlr, &minf]);
        let tkhd = atom(b"tkhd", &[&be(&[3, 0, 0, 1, 0, length, 0, 0, 0, 0]), &be(&MATRIX), &be(&[s.width << 16, s.height << 16])]);
        let mvhd = atom(b"mvhd", &[&be(&[0, 0, 0, scale, length, 0x1_0000, 0x0100_0000, 0, 0]), &be(&MATRIX), &be(&[0, 0, 0, 0, 0, 0, 2])]);
        atom(b"moov", &[&mvhd, &atom(b"trak", &[&tkhd, &mdia])])
    };
    // The size of the index does not depend on the places in it.
    let head = if large { 16 } else { 8 };
    let start = ftyp.len() as u64 + index(0).len() as u64 + head;
    let mut out = ftyp;
    out.extend(index(start));
    if large {
        out.extend(be(&[1]));
        out.extend_from_slice(b"mdat");
        out.extend((bytes + 16).to_be_bytes());
    } else {
        out.extend(be(&[bytes as u32 + 8]));
        out.extend_from_slice(b"mdat");
    }
    s.frames.iter().for_each(|f| out.extend_from_slice(f));
    Ok(out)
}
