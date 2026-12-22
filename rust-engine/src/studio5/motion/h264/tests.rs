use super::bits::{BitWriter, nal, ue_len};
use super::{Encoder, Stream, mp4};

#[test]
fn the_bit_writer_gives_the_codes_of_the_standard() {
    let mut w = BitWriter::default();
    (0..5).for_each(|v| w.ue(v));
    [1, -1, 2].into_iter().for_each(|v| w.se(v));
    // 1 010 011 00100 00101, then 010 011 00100, then the stop bit.
    assert_eq!(w.finish(), [0b1010_0110, 0b0100_0010, 0b1010_0110, 0b0100_1000]);
    assert!((0..300u32).all(|v| ue_len(v) == 2 * (v + 1).ilog2() + 1));
    assert_eq!(nal(0x65, &[0, 0, 0, 0, 0, 1, 0, 0, 4]), [0x65, 0, 0, 3, 0, 0, 3, 0, 1, 0, 0, 4]);
}

fn stream(w: u32, h: u32, rate: (u32, u32), frames: usize, moves: usize) -> Stream {
    let mut e = Encoder::new(w, h, rate, 80).unwrap();
    for k in 0..frames {
        let picture: Vec<u8> = (0..(w * h) as usize)
            .flat_map(|i| {
                let (x, y) = (i % w as usize + k * moves, i / w as usize);
                [(x * 9) as u8, (y * 7) as u8, (x * y) as u8, 255]
            })
            .collect();
        e.push(&picture, w).unwrap();
    }
    e.finish().unwrap()
}

/// The boxes in a part of the file: name and content.
fn boxes(d: &[u8]) -> Vec<(&[u8], &[u8])> {
    let (mut out, mut at) = (Vec::new(), 0);
    while at < d.len() {
        let size = u32::from_be_bytes(d[at..at + 4].try_into().unwrap()) as usize;
        assert!(size >= 8 && at + size <= d.len());
        out.push((&d[at + 4..at + 8], &d[at + 8..at + size]));
        at += size;
    }
    out
}

fn find<'a>(d: &'a [u8], path: &[&[u8]]) -> &'a [u8] {
    path.iter().fold(d, |d, name| boxes(d).into_iter().find(|b| b.0 == *name).unwrap().1)
}

fn numbers(d: &[u8]) -> Vec<u32> {
    d.chunks_exact(4).map(|c| u32::from_be_bytes(c.try_into().unwrap())).collect()
}

#[test]
fn the_index_of_the_file_agrees_with_the_pictures() {
    let s = stream(21, 18, (24_000, 1001), 3, 2);
    assert_eq!((s.width, s.height, &s.keys[..]), (22, 18, &[0][..]));
    let file = mp4::write(&s).unwrap();
    let names: Vec<&[u8]> = boxes(&file).iter().map(|b| b.0).collect();
    assert_eq!(names, [b"ftyp", b"moov", b"mdat"], "the index comes first");
    let table: [&[u8]; 5] = [b"moov", b"trak", b"mdia", b"minf", b"stbl"];
    let get = |name: &'static [u8]| numbers(find(find(&file, &table), &[name]));
    assert_eq!(get(b"stts"), [0, 1, 3, 1001]);
    assert_eq!(get(b"stss"), [0, 1, 1]);
    let sizes = get(b"stsz");
    assert_eq!(sizes[..3], [0, 0, 3]);
    let places = get(b"stco");
    for (i, frame) in s.frames.iter().enumerate() {
        let (at, size) = (places[2 + i] as usize, sizes[3 + i] as usize);
        assert_eq!(&file[at..at + size], &frame[..]);
    }
    assert_eq!(find(&file, &[b"mdat"]).len(), s.frames.iter().map(Vec::len).sum::<usize>());
    let time = numbers(find(&file, &[b"moov", b"trak", b"mdia", b"mdhd"]));
    assert_eq!(time[3..5], [24_000, 3 * 1001]);
}

#[test]
fn a_picture_without_changes_needs_almost_no_data() {
    let s = stream(64, 48, (25, 1), 130, 0);
    assert_eq!(s.keys, [0, 125]);
    assert!(s.frames[0].len() > 200 && s.frames[1..125].iter().all(|f| f.len() < 24));
    assert_eq!(s.sps[1..3], [66, 0xc0], "Constrained Baseline");
    let mut e = Encoder::new(64, 48, (25, 1), 80).unwrap();
    assert!(e.push(&[0; 64], 4).is_err() && e.push(&[], 0).is_err() && e.finish().is_err());
    assert!(Encoder::new(0, 4, (25, 1), 80).is_err() && Encoder::new(40_000, 4, (25, 1), 80).is_err());
}
