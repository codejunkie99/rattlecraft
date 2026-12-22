//! One export command for each flat file format, and PGM files of any document.
//!
//! The parameters of a command are the options that its encoder has. An export window reads
//! them from [`crate::studio5::params`], so it shows no option without an effect. The JPEG
//! encoder writes baseline files, and the WebP encoder writes lossless files. There is no
//! parameter for a progressive JPEG file, for chroma subsampling or for a lossy WebP file.

use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use crate::rt_core::color::{BitDepth, Rgba8};
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::SaveRequest;
use crate::studio5::color::builtin::Loaded;
use crate::studio5::color::icc::{Class, Intent, Profile, Space};
use crate::studio5::color::profiles;
use crate::studio5::color::transform::Transform;
use crate::studio5::color::writer::{Version, gray_profile};
use crate::studio5::deep;
use crate::studio5::deep::pixels::{self, Planes};
use crate::studio5::deep::resample::{Kernel, resize};
use crate::studio5::params::{ParamSpec, Params, Unit};
use crate::studio5::project::{export, file};

macro_rules! command {
    ($id:literal, $label:literal, $text:literal) => {
        CommandSpec { id: $id, label: $label, menu: "File", shortcut: None, description: $text }
    };
}

pub const COMMANDS: &[CommandSpec] = &[
    command!("file.export.exportPng", "Export PNG…", "Write a PNG file with 8 or 16 bits in each channel"),
    command!("file.export.exportJpeg", "Export JPEG…", "Write a baseline JPEG file with a quality"),
    command!("file.export.exportWebp", "Export WebP…", "Write a lossless WebP file"),
    command!("file.export.exportTiff", "Export TIFF…", "Write a TIFF file with a bit depth and a compression"),
    command!("file.export.exportExr", "Export OpenEXR…", "Write an OpenEXR file with linear light"),
    command!("file.export.exportPgm", "Export PGM…", "Write a gray PGM file of any document"),
    command!("file.export.exportPpm", "Export PPM…", "Write a PPM file of any document"),
];

const SCALE: ParamSpec = ParamSpec::int("scale", "Scale", Unit::Percent, 1, 1600, 100);
const MATTE: ParamSpec = ParamSpec::color("matte", "Matte", [255, 255, 255]);
const PROFILE: ParamSpec = ParamSpec::bool("embedProfile", "Embed Color Profile", true);
const METADATA: ParamSpec = ParamSpec::choice("metadata", "Metadata", &["all", "copyright", "none"], 0);
const NO_PLACE: ParamSpec = ParamSpec::bool("removeGps", "Remove the Location", false);
const TILES: ParamSpec = ParamSpec::int("tileSize", "Tile Size (0 = No Tiles)", Unit::None, 0, 4096, 0);
/// `document` keeps the depth of the document, as far as the format has it.
const BITS: ParamSpec = ParamSpec::choice("bits", "Bits in Each Channel", &["document", "8", "16"], 0);

struct Format {
    id: &'static str,
    /// The first extension is the default.
    extensions: &'static [&'static str],
    params: &'static [ParamSpec],
}

const FORMATS: &[Format] = &[
    Format {
        id: "file.export.exportPng",
        extensions: &["png"],
        params: &[BITS, SCALE, PROFILE, METADATA, NO_PLACE, ParamSpec::file("path", "File", &["png"], true)],
    },
    Format {
        id: "file.export.exportJpeg",
        extensions: &["jpg", "jpeg"],
        params: &[
            ParamSpec::int("quality", "Quality", Unit::Percent, 1, 100, 92),
            SCALE,
            MATTE,
            PROFILE,
            METADATA,
            NO_PLACE,
            ParamSpec::file("path", "File", &["jpg", "jpeg"], true),
        ],
    },
    Format {
        id: "file.export.exportWebp",
        extensions: &["webp"],
        params: &[SCALE, PROFILE, METADATA, NO_PLACE, ParamSpec::file("path", "File", &["webp"], true)],
    },
    Format {
        id: "file.export.exportTiff",
        extensions: &["tif", "tiff"],
        params: &[
            ParamSpec::choice("bits", "Bits in Each Channel", &["document", "8", "16", "32"], 0),
            ParamSpec::choice("compression", "Compression", &["lzw", "deflate", "packbits", "none"], 0),
            ParamSpec::bool("predictor", "Store Differences Between Pixels", true),
            ParamSpec::choice("byteOrder", "Byte Order", &["little", "big"], 0),
            ParamSpec::bool("planar", "One Plane for Each Channel", false),
            TILES,
            SCALE,
            PROFILE,
            METADATA,
            NO_PLACE,
            ParamSpec::file("path", "File", &["tif", "tiff"], true),
        ],
    },
    Format {
        id: "file.export.exportExr",
        extensions: &["exr"],
        params: &[
            ParamSpec::choice("pixelType", "Pixel Type", &["half", "float"], 0),
            ParamSpec::choice("compression", "Compression", &["zip", "zips", "piz", "rle", "none"], 0),
            TILES,
            SCALE,
            ParamSpec::file("path", "File", &["exr"], true),
        ],
    },
    Format { id: "file.export.exportPgm", extensions: &["pgm"], params: &[BITS, SCALE, MATTE, ParamSpec::file("path", "File", &["pgm"], true)] },
    Format { id: "file.export.exportPpm", extensions: &["ppm"], params: &[BITS, SCALE, MATTE, ParamSpec::file("path", "File", &["ppm"], true)] },
];

fn find(id: &str) -> Option<&'static Format> {
    FORMATS.iter().find(|f| f.id == id)
}

pub fn params(id: &str) -> Option<&'static [ParamSpec]> {
    find(id).map(|f| f.params)
}

pub fn dispatch(session: &StudioSession, id: &str, params: &Value) -> Option<Result<Value, String>> {
    find(id).map(|f| run(session, f, params))
}

fn run(session: &StudioSession, format: &Format, params: &Value) -> Result<Value, String> {
    let mut options = params.as_object().cloned().unwrap_or_default();
    // The choice has texts, and the encoders read a number.
    if let Some(bits) = Params(params).get("bits").and_then(Value::as_str) {
        if bits == "document" {
            options.remove("bits");
        } else {
            let n: u32 = bits.parse().map_err(|_| format!("`bits` is {bits:?}, but it must be a number or \"document\""))?;
            options.insert("bits".into(), json!(n));
        }
    }
    let options = Value::Object(options);
    let p = Params(&options);
    p.str("path")?;
    p.bool("embedProfile", true)?;
    let ext = format.extensions[0];
    let mut path = session.output_path(&options, &file::file_name(&session.title, ext));
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase) {
        None => {
            path.set_extension(ext);
        }
        Some(e) if format.extensions.contains(&e.as_str()) => {}
        Some(e) => return Err(format!("The name of the file ends with .{e}, but this command writes .{ext} files")),
    }
    if session.path.as_ref() == Some(&path) {
        return Err("The export would replace the file of the document. Give another `path`.".into());
    }
    let scale_pct = p.u32("scale", 100, 1..=1600)?;
    let (width, height) = export::scaled_size(session.doc.w, session.doc.h, scale_pct)?;
    let (written, bytes) = if matches!(ext, "pgm" | "ppm") {
        session.io.resolve_write(&path)?;
        let data = encode_pnm(session, &SaveRequest { ext, quality: 100, scale_pct, params: &options })?;
        (session.io.write(&path, &data)?, data.len())
    } else {
        session.save_path(&path, &options)?
    };
    Ok(json!({"ok": true, "path": written.display().to_string(), "bytes": bytes, "format": ext, "width": width, "height": height}))
}

/// The transform from a color of the document to its gray value. The gray value has the
/// luminance of the color and the tone curve of the document profile. The result is `None` for
/// a gray document, because its three channels are equal.
fn to_gray(session: &StudioSession) -> Result<Option<Arc<Transform>>, String> {
    let from = profiles::document(session);
    let p: &Profile = &from.profile;
    if p.space == Space::Gray {
        return Ok(None);
    }
    let to = match &p.matrix {
        Some(m) => Loaded::new(gray_profile(Version::V4, Class::Display, "Gray of the document", &m.curves[1]))?,
        // A profile with tables has no curve that a gray profile can use.
        None => profiles::working(session, Space::Gray),
    };
    profiles::between(p, &to.profile, Intent::RelativeColorimetric, false).map(Some)
}

/// A PGM or PPM file of any document, with 8 or 16 bits in each channel. Transparent pixels show
/// the color `matte`. These files cannot store a profile: the values keep the tone curve of the
/// document profile.
pub fn encode_pnm(session: &StudioSession, request: &SaveRequest) -> Result<Vec<u8>, String> {
    let p = Params(request.params);
    let wide = match p.u32("bits", 0, 0..=64)? {
        0 => session.bit_depth != BitDepth::U8,
        8 => false,
        16 => true,
        n => return Err(format!("`bits` is {n}, but a PNM file has 8 or 16")),
    };
    // A document with 32 bits has linear light, and the file has encoded values.
    let linear = crate::studio5::deep::is_linear(session.bit_depth);
    let matte = p.color("matte", Rgba8::white())?;
    let matte = [matte.r, matte.g, matte.b].map(|v| if linear { pixels::decode(v as f32 / 255.0) } else { v as f32 / 255.0 });
    let gray = if request.ext == "pgm" { to_gray(session)? } else { None };
    let (w, h) = export::scaled_size(session.doc.w, session.doc.h, request.scale_pct)?;
    let (w, h) = (w as usize, h as usize);
    let mut image = Planes::from(deep::flat_pixels(session)?);
    if (image.w, image.h) != (w, h) {
        image = resize(&image, w, h, Kernel::Bicubic);
    }
    let (kind, colors) = if request.ext == "pgm" { ("P5", 1usize) } else { ("P6", 3usize) };
    let size = if wide { 2usize } else { 1usize };
    let mut out = format!("{kind}\n{w} {h}\n{}\n", if wide { 65535 } else { 255 }).into_bytes();
    let (start, row) = (out.len(), w * colors * size);
    out.resize(start + row * h, 0);
    out[start..].par_chunks_exact_mut(row).zip(image.data.par_chunks_exact(w * 4)).for_each(|(dst, src)| {
        for (dst, px) in dst.chunks_exact_mut(colors * size).zip(src.chunks_exact(4)) {
            let a = px[3].clamp(0.0, 1.0);
            let mut c: [f32; 3] = std::array::from_fn(|i| {
                let v = px[i] * a + matte[i] * (1.0 - a);
                if linear { pixels::encode(v) } else { v }
            });
            if let Some(t) = &gray {
                c = [t.rgb(c.map(f64::from))[0] as f32; 3];
            }
            for (d, v) in dst.chunks_exact_mut(size).zip(c) {
                if wide {
                    d.copy_from_slice(&pixels::round16(v).to_be_bytes());
                } else {
                    d[0] = pixels::round8(v);
                }
            }
        }
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Four pixels: black, red, white and transparent.
    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 4, 1, Rgba8::new(0, 0, 0, 255));
        for (x, c) in [Rgba8::new(255, 0, 0, 255), Rgba8::new(255, 255, 255, 255), Rgba8::new(9, 9, 9, 0)].into_iter().enumerate() {
            s.doc.layers[0].pixels.set_pixel(x as u32 + 1, 0, c);
        }
        s
    }

    fn encode(s: &StudioSession, ext: &str, params: Value) -> Result<Vec<u8>, String> {
        encode_pnm(s, &SaveRequest { ext, quality: 100, scale_pct: 100, params: &params })
    }

    #[test]
    fn pgm_has_the_luminance_in_8_and_16_bits() {
        let s = session();
        let f = encode(&s, "pgm", json!({})).unwrap();
        assert!(f.starts_with(b"P5\n4 1\n255\n"));
        let v = &f[f.len() - 4..];
        // Red has 0.2225 of the luminance of white in an sRGB profile, and 0.2225 is 130 in the
        // sRGB curve.
        assert_eq!((v[0], v[2], v[3]), (0, 255, 255));
        assert!(v[1].abs_diff(130) <= 2, "{v:?}");
        let f = encode(&s, "pgm", json!({"bits": 16, "matte": "#000000"})).unwrap();
        assert!(f.starts_with(b"P5\n4 1\n65535\n"));
        assert_eq!(f[f.len() - 8..][..2], [0, 0]);
        assert_eq!(f[f.len() - 4..], [255, 255, 0, 0]);
        assert!(encode(&s, "pgm", json!({"bits": 12})).is_err());
    }

    #[test]
    fn ppm_keeps_the_colors() {
        let f = encode(&session(), "ppm", json!({})).unwrap();
        assert_eq!(f, b"P6\n4 1\n255\n\0\0\0\xff\0\0\xff\xff\xff\xff\xff\xff");
    }

    #[test]
    fn each_command_has_a_format_with_a_file() {
        for c in COMMANDS {
            let list = params(c.id).unwrap_or_else(|| panic!("{} has no format", c.id));
            assert!(list.iter().any(|p| p.key == "path"), "{}", c.id);
        }
        assert_eq!(COMMANDS.len(), FORMATS.len());
    }

    #[test]
    fn formats_without_a_codec_give_their_name() {
        let mut s = session();
        let files: [(&str, &[u8]); 5] = [
            ("JPEG XL", b"\xff\x0a\0\0"),
            ("JPEG 2000", b"\0\0\0\x0cjP  \r\n\x87\n"),
            ("JPEG 2000", b"\xff\x4f\xff\x51\0"),
            ("AVIF", b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif"),
            ("HEIC", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"),
        ];
        for (name, data) in files {
            let e = s.open_bytes("x", data, None).unwrap_err();
            assert!(e.contains(name), "{e}");
        }
        for (ext, name) in [("jxl", "JPEG XL"), ("avif", "AVIF"), ("heic", "HEIC"), ("jp2", "JPEG 2000")] {
            let params = json!({});
            let e = s.encode_document(&SaveRequest { ext, quality: 90, scale_pct: 100, params: &params }).unwrap_err();
            assert!(e.contains(name), "{e}");
        }
    }

    #[test]
    fn wrong_options_give_errors() {
        let s = session();
        let run = |id: &str, p: Value| dispatch(&s, id, &p).unwrap();
        assert!(run("file.export.exportPng", json!({"path": "x.jpg"})).unwrap_err().contains(".jpg"));
        assert!(run("file.export.exportPng", json!({"path": 5})).is_err());
        assert!(run("file.export.exportTiff", json!({"bits": "many"})).is_err());
        assert!(run("file.export.exportPgm", json!({"scale": 0})).is_err());
        assert!(dispatch(&s, "file.export.exportOther", &json!({})).is_none());
    }
}
