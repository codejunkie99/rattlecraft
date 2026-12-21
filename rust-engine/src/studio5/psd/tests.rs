//! Tests of the complete reader and writer with files from `testdata`.
//!
//! `testdata` has files from a separate Python program that writes the structures by hand from
//! the specification, and files from ImageMagick (`im_*`).

use super::bytes::Blob;
use super::model::*;

macro_rules! files {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("testdata/", $name)).as_slice())),*]
    };
}

pub const FILES: &[(&str, &[u8])] = files![
    "layers.psd",
    "adjust.psd",
    "deep16.psb",
    "deep16.psd",
    "deep32.psd",
    "gray.psd",
    "cmyk.psd",
    "lab.psb",
    "bitmap.psd",
    "indexed.psd",
    "duotone.psd",
    "multi.psd",
    "gray16.psd",
    "rgb32.psd",
    "rgba_merged.psd",
    "im_rgb8.psd",
    "im_gray16.psd",
    "im_cmyk8.psd",
    "im_layers8.psd",
    "im_layers16.psb",
    "im_bilevel.psd",
    "im_palette.psd",
    "im_zip.psd",
    "im_raw.psd",
];

pub fn file(name: &str) -> &'static [u8] {
    FILES.iter().find(|f| f.0 == name).map(|f| f.1).expect("a test file")
}

/// Deterministic pseudo-random numbers for the damage tests.
pub struct Random(pub u32);

impl Random {
    pub fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % below.max(1)
    }
}

/// Changes some bytes, and sometimes removes or repeats a part.
pub fn damage(data: &[u8], rng: &mut Random) -> Vec<u8> {
    let mut v = data.to_vec();
    for _ in 0..1 + rng.next(4) {
        let at = rng.next(v.len());
        match rng.next(8) {
            0 => v[at] = 0xff,
            1 => v[at] = 0,
            2 => v[at] ^= 1 << rng.next(8),
            3 => {
                let n = (at + 4).min(v.len());
                v[at..n].fill(0xff);
            }
            4 => {
                let end = (at + rng.next(40)).min(v.len());
                v.drain(at..end);
            }
            5 => {
                let end = (at + rng.next(40)).min(v.len());
                let part = v[at..end].to_vec();
                v.splice(at..at, part);
            }
            _ => v[at] = rng.next(256) as u8,
        }
        if v.is_empty() {
            break;
        }
    }
    v
}

#[test]
fn each_file_is_equal_after_a_round_trip_of_the_model() {
    for (name, data) in FILES {
        let f = File::parse(&Blob::from(*data)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(f.layers.damage, None, "{name}");
        // ImageMagick does not write a global mask. Its layer section ends with some zero bytes.
        let tail = if name.starts_with("im_") { 3 } else { 0 };
        assert!(f.resources.tail.is_empty() && f.layers.tail.len() <= tail, "{name}: unread bytes");
        assert!(f.records().iter().all(|r| r.tail.is_empty()), "{name}: unread bytes in a layer");
        assert!(f.write().unwrap() == *data, "{name}: the bytes are different");
    }
}

#[test]
fn the_model_has_all_parts() {
    let f = File::parse(&Blob::from(file("layers.psd"))).unwrap();
    let names: Vec<_> = f.records().iter().map(|r| String::from_utf8_lossy(r.short_name()).into_owned()).collect();
    assert_eq!(
        names,
        [
            "Background",
            "</Layer group>",
            "Child",
            "Clipped",
            "Group 1",
            "Effects",
            "Color Fill 1",
            "Gradient Fill 1",
            "Pattern Fill 1",
            "Hi, Gr",
            "Shape 1",
            "Placed"
        ]
    );
    let child = &f.records()[2];
    let keys: Vec<_> = child.blocks.iter().map(|b| String::from_utf8_lossy(&b.key).into_owned()).collect();
    assert_eq!(
        keys,
        ["luni", "lyid", "lnsr", "clbl", "infx", "knko", "lspf", "lclr", "fxrp", "iOpa", "shmd", "zzzz"]
    );
    // The length of this block does not include its pad byte.
    let odd = child.blocks.last().unwrap();
    assert_eq!((odd.raw().unwrap().len(), odd.pad.len()), (7, 1));
    assert_eq!(child.rect, Rect { top: 1, left: 2, bottom: 11, right: 14 });
    assert_eq!(child.channels.iter().map(|c| c.id).collect::<Vec<_>>(), [-1, 0, 1, 2, -2]);
    let doc: Vec<_> = f.layers.blocks.iter().map(|b| String::from_utf8_lossy(&b.key).into_owned()).collect();
    assert_eq!(doc, ["Patt", "FMsk", "lnk2", "cinf", "Txt2", "qqqq"]);
    assert_eq!(f.resources.get(1037).unwrap()[..], [0, 0, 0, 77]);
    assert_eq!(f.resources.items.iter().find(|i| i.id == 2000).unwrap().name(), "Path 1");
    // Documents with more than 8 bits keep the layers in a block.
    for (name, key, wide) in [("deep16.psb", b"Lr16", true), ("deep16.psd", b"Lr16", false), ("deep32.psd", b"Lr32", false)] {
        let f = File::parse(&Blob::from(file(name))).unwrap();
        assert_eq!(f.records().len(), 2, "{name}");
        assert_eq!((&f.layers.blocks[0].key, f.layers.blocks[0].wide), (key, wide));
        assert!(f.layers.main.as_ref().is_some_and(|m| m.layers.is_empty()));
    }
}

#[test]
fn each_part_of_a_file_and_each_damaged_file_is_safe() {
    for (name, data) in FILES {
        for n in 0..data.len() {
            if n > 3000 && n % 7 != 0 {
                continue;
            }
            if let Ok(f) = File::parse(&Blob::from(&data[..n])) {
                assert!(f.write().unwrap() == data[..n], "{name} cut at {n}");
            }
        }
        let mut rng = Random(data.len() as u32 | 1);
        for i in 0..400 {
            let bad = damage(data, &mut rng);
            if let Ok(f) = File::parse(&Blob::from(&bad[..])) {
                assert!(f.write().unwrap() == bad, "{name}, change {i}");
                let to = if f.header.version == Version::Psd { Version::Psb } else { Version::Psd };
                let _ = f.clone().convert(to);
            }
        }
    }
}

#[test]
fn a_file_changes_between_psd_and_psb_and_back() {
    for (name, data) in FILES {
        let f = File::parse(&Blob::from(*data)).unwrap();
        let (from, to) = if f.header.version == Version::Psd { (Version::Psd, Version::Psb) } else { (Version::Psb, Version::Psd) };
        let mut g = f.clone();
        g.convert(to).unwrap();
        let other = g.write().unwrap();
        assert_ne!(other, *data, "{name}");
        let mut g = File::parse(&Blob::new(other)).unwrap();
        assert_eq!((g.header.version, g.layers.damage.clone(), g.records().len()), (to, None, f.records().len()), "{name}");
        g.convert(from).unwrap();
        assert!(g.write().unwrap() == *data, "{name}");
    }
}

#[test]
fn a_block_keeps_its_bytes_when_the_data_is_equal() {
    let mut f = File::parse(&Blob::from(file("layers.psd"))).unwrap();
    let before = f.clone();
    let blocks = &mut f.layer_info_mut().unwrap().layers[2].blocks;
    blocks.set_block(b"zzzz", vec![1, 2, 3, 4, 5, 6, 7], false);
    blocks.set_block(b"lyid", vec![0, 0, 0, 3], false);
    f.resources.set(1037, vec![0, 0, 0, 77]);
    assert_eq!(f, before);
    f.layer_info_mut().unwrap().layers[2].blocks.set_block(b"lyid", vec![0, 0, 0, 4], false);
    f.layer_info_mut().unwrap().layers[2].blocks.set_block(b"newb", vec![9], false);
    f.resources.set_named(2000, Some("Größe"), vec![1, 2, 3]);
    let g = File::parse(&Blob::new(f.write().unwrap())).unwrap();
    assert_eq!(g.records()[2].blocks.block(b"newb").unwrap()[..], [9, 0, 0, 0]);
    let path = g.resources.items.iter().find(|i| i.id == 2000).unwrap();
    assert_eq!((path.name().as_str(), &path.data[..], path.pad.len()), ("Gr??e", &[1u8, 2, 3][..], 1));
}
