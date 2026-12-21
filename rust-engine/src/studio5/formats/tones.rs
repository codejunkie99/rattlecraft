//! Settings files of the adjustments: curves (ACV), levels (ALV), hue and saturation (AHU),
//! channel mixer (CHA) and lookup tables (CUBE, 3DL, LOOK). Each file becomes a preset of the
//! user in the adjustment area.
//!
//! The first four formats have no signature, so the file extension selects the reader.

use std::sync::Arc;

use serde_json::{Value, json};

use super::bytes::Reader;
use crate::session::StudioSession;
use crate::studio5::adjust::curve::Curve;
use crate::studio5::adjust::lut;
use crate::studio5::adjust::model::{Adjustment, ChannelMixer, ColorLookup, Curves, HueSaturation, Levels, LevelsChannel};
use crate::studio5::adjust::presets::Preset;

/// The file extensions of this module.
pub const EXTENSIONS: &[&str] = &["acv", "alv", "ahu", "cha", "cube", "3dl", "look"];

/// Reads a settings file and adds it to the presets of the user. `None`: the file has another
/// format.
pub fn import(session: &mut StudioSession, ext: &str, name: &str, bytes: &[u8]) -> Option<Result<Value, String>> {
    let model = read(ext, name, bytes)?;
    Some(model.map(|model| {
        let key = model.key();
        let list = Arc::make_mut(&mut session.v5.adjust.presets);
        list.retain(|q| q.name != name || q.model.key() != key);
        list.push(Preset { name: name.to_string(), model });
        json!({"ok": true, "kind": "adjustments", "type": key, "name": name, "count": 1, "skipped": 0})
    }))
}

/// Reads one settings file. The values are checked.
pub fn read(ext: &str, name: &str, bytes: &[u8]) -> Option<Result<Adjustment, String>> {
    let result = match ext {
        "acv" => curves(bytes),
        "alv" => levels(bytes),
        "ahu" => hue(bytes),
        "cha" => mixer(bytes),
        _ if EXTENSIONS.contains(&ext) || is_cube(bytes) => {
            let file = format!("{name}.{ext}");
            lut::parse(&file, bytes).map(|t| Adjustment::ColorLookup(ColorLookup { table: Some(Arc::new(t)), file, ..Default::default() }))
        }
        _ => return None,
    };
    Some(result.and_then(|mut a| a.validate().map(|()| a)))
}

/// True for text with the size line of a CUBE file in its first 4096 bytes.
fn is_cube(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    [b"LUT_3D_SIZE", b"LUT_1D_SIZE"].iter().any(|key| head.windows(key.len()).any(|w| w == key.as_slice()))
}

fn version(r: &mut Reader, known: &[u16], what: &str) -> Result<(), String> {
    let v = r.u16be()?;
    if known.contains(&v) { Ok(()) } else { Err(format!("Version {v} of a {what} file is not supported")) }
}

/// The first curve is for all channels. Red, green and blue follow.
fn curves(bytes: &[u8]) -> Result<Adjustment, String> {
    let mut r = Reader::new(bytes, "ACV");
    version(&mut r, &[1, 4], "curves")?;
    let count = r.u16be()? as usize;
    r.fits(count, 10)?;
    let mut out = Curves::default();
    for i in 0..count {
        let n = r.u16be()? as usize;
        if !(2..=19).contains(&n) {
            return Err(format!("A curve has {n} points, but 2 to 19 are possible"));
        }
        let mut points = Vec::with_capacity(n);
        for _ in 0..n {
            // The output comes before the input.
            let (output, input) = (r.u16be()?, r.u16be()?);
            points.push([input as f32, output as f32]);
        }
        if let Some(c) = out.channels.get_mut(i) {
            *c = Curve { points, pencil: None };
        }
    }
    Ok(Adjustment::Curves(out))
}

/// Records of five numbers. The first is for all channels. Red, green and blue follow.
fn levels(bytes: &[u8]) -> Result<Adjustment, String> {
    let mut r = Reader::new(bytes, "ALV");
    version(&mut r, &[2], "levels")?;
    let mut out = Levels::default();
    for c in &mut out.channels {
        let (input_black, input_white) = (r.i16be()? as i32, r.i16be()? as i32);
        let (output_black, output_white) = (r.i16be()? as i32, r.i16be()? as i32);
        *c = LevelsChannel { input_black, input_white, output_black, output_white, gamma: r.i16be()? as f32 / 100.0 };
    }
    Ok(Adjustment::Levels(out))
}

fn hue(bytes: &[u8]) -> Result<Adjustment, String> {
    let mut r = Reader::new(bytes, "AHU");
    version(&mut r, &[2], "hue and saturation")?;
    let mut out = HueSaturation { colorize: r.u8()? != 0, ..Default::default() };
    r.skip(1)?;
    out.colorize_hue = (r.i16be()? as i32).rem_euclid(360);
    out.colorize_saturation = r.i16be()? as i32;
    out.colorize_lightness = r.i16be()? as i32;
    (out.hue, out.saturation, out.lightness) = (r.i16be()? as i32, r.i16be()? as i32, r.i16be()? as i32);
    for range in &mut out.ranges {
        for b in &mut range.bounds {
            *b = (r.i16be()? as i32).rem_euclid(360);
        }
        (range.hue, range.saturation, range.lightness) = (r.i16be()? as i32, r.i16be()? as i32, r.i16be()? as i32);
    }
    Ok(Adjustment::HueSaturation(out))
}

/// Rows of five numbers: four channels and a constant. An RGB image does not use the fourth.
fn mixer(bytes: &[u8]) -> Result<Adjustment, String> {
    let mut r = Reader::new(bytes, "CHA");
    version(&mut r, &[1], "channel mixer")?;
    let mut out = ChannelMixer { monochrome: r.u16be()? != 0, ..Default::default() };
    let mut row = || -> Result<[i32; 4], String> {
        let v = [r.i16be()?, r.i16be()?, r.i16be()?, r.i16be()?, r.i16be()?].map(i32::from);
        Ok([v[0], v[1], v[2], v[4]])
    };
    if out.monochrome {
        out.gray = row()?;
    } else {
        (out.red, out.green, out.blue) = (row()?, row()?, row()?);
    }
    Ok(Adjustment::ChannelMixer(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn words(v: &[i16]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    /// One file of each binary format.
    fn files() -> [(&'static str, Vec<u8>); 4] {
        let mut acv = vec![4, 4, 3, 0, 0, 160, 128, 255, 255];
        (0..3).for_each(|_| acv.extend([2, 0, 0, 255, 255]));
        let mut alv = vec![2];
        (0..29).for_each(|i| alv.extend([i, 250, 0, 255, 120]));
        let mut ahu = vec![2, 0, 0, 25, 0, 20, -30, 5];
        [315, 15, 75, 135, 195, 255].into_iter().for_each(|v| ahu.extend([v, (v + 30) % 360, (v + 60) % 360, (v + 90) % 360, 7, 0, 0]));
        let mut cha = vec![1, 0];
        [[90, 10, 0, 0, 3], [0, 100, 0, 0, 0], [5, 0, 95, 0, -2]].into_iter().for_each(|v| cha.extend(v));
        [("acv", words(&acv)), ("alv", words(&alv)), ("ahu", words(&ahu)), ("cha", words(&cha))]
    }

    #[test]
    fn files_become_presets_with_the_same_values() {
        let mut s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
        for (ext, data) in files() {
            let r = import(&mut s, ext, "Mine", &data).unwrap().unwrap();
            assert_eq!(r["kind"], "adjustments", "{ext}");
        }
        let list = &s.v5.adjust.presets;
        assert_eq!(list.len(), 4);
        let Adjustment::Curves(c) = &list[0].model else { panic!("no curves") };
        assert_eq!(c.channels[0].points[1], [128.0, 160.0]);
        let Adjustment::Levels(l) = &list[1].model else { panic!("no levels") };
        assert_eq!((l.channels[2].input_black, l.channels[2].input_white, l.channels[2].gamma), (2, 250, 1.2));
        let Adjustment::HueSaturation(h) = &list[2].model else { panic!("no hue") };
        assert_eq!((h.hue, h.saturation, h.lightness, h.ranges[1].hue, h.ranges[0].bounds), (20, -30, 5, 7, [315, 345, 15, 45]));
        let Adjustment::ChannelMixer(m) = &list[3].model else { panic!("no mixer") };
        assert_eq!((m.red, m.blue), ([90, 10, 0, 3], [5, 0, 95, -2]));
    }

    #[test]
    fn a_table_becomes_a_color_lookup() {
        let mut cube = String::from("LUT_3D_SIZE 2\n");
        for i in 0..8 {
            cube += &format!("{} {} {}\n", i & 1, i >> 1 & 1, i >> 2 & 1);
        }
        for ext in ["cube", "txt"] {
            let a = read(ext, "x", cube.as_bytes()).unwrap().unwrap();
            assert_eq!(a.key(), "colorLookup", "{ext}");
        }
        assert!(read("aco", "x", &[0, 1, 0, 0]).is_none());
    }

    #[test]
    fn cut_and_wrong_files_give_errors() {
        for (ext, data) in files() {
            // The levels file has more records than the reader needs.
            let used = if ext == "alv" { 42 } else { data.len() };
            for n in 0..used {
                assert!(read(ext, "x", &data[..n]).unwrap().is_err(), "{ext} with {n} bytes");
            }
        }
        assert!(read("acv", "x", &words(&[4, 1, 2, 0, 0, 300, 300])).unwrap().is_err());
    }
}
