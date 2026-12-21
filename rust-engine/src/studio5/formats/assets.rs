//! Files from layers: assets with the names of the layers, a favicon set and a sprite sheet.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::bytes::Put;
use super::ora::{draw_layer, layer_name};
use super::png::{self, Effort};
use super::scale::{self, Kernel};
use super::web::{bounds, crop, encode_file, file_name};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "file.export.assets",
        label: "Export Assets from Layer Names…",
        menu: "File",
        shortcut: None,
        description: "Write a file for each layer with a name such as `200% hero.jpg80`",
    },
    CommandSpec {
        id: "file.export.favicons",
        label: "Export Favicons…",
        menu: "File",
        shortcut: None,
        description: "Write favicon.ico, PNG icons, a web manifest and the HTML tags",
    },
    CommandSpec {
        id: "file.export.spriteSheet",
        label: "Export Sprite Sheet…",
        menu: "File",
        shortcut: None,
        description: "Pack the visible layers into one PNG file with a JSON list",
    },
];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "file.export.assets" => const { &[ParamSpec::file("dir", "Folder", &[], true)] },
        "file.export.favicons" => const { &[ParamSpec::file("dir", "Folder", &[], true), ParamSpec::text("name", "Name of the site", "")] },
        "file.export.spriteSheet" => {
            const {
                &[
                    ParamSpec::file("path", "PNG file", &["png"], true),
                    ParamSpec::int("padding", "Padding", Unit::Pixels, 0, 256, 2),
                    ParamSpec::int("maxWidth", "Largest width", Unit::Pixels, 16, 16_384, 2048),
                ]
            }
        }
        _ => &[],
    }
}

/// One file that a layer name asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub format: &'static str,
    pub quality: u8,
    /// Scale factor, when the name has no size in pixels.
    pub scale: f32,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Reads a layer name with the rules of the asset generator: `size name.extquality`, with
/// `,` or `+` between the files. Parts without a known extension are not files.
pub fn parse_name(name: &str) -> Vec<Asset> {
    name.split([',', '+']).filter_map(|p| parse_part(p.trim())).collect()
}

fn parse_part(part: &str) -> Option<Asset> {
    let mut a = Asset { name: String::new(), format: "", quality: 80, scale: 1.0, width: None, height: None };
    let mut rest = part;
    if let Some((first, tail)) = part.split_once(char::is_whitespace) {
        let side = |s: &str| -> Option<Option<u32>> {
            let s = s.trim().trim_end_matches("px");
            if s == "?" { Some(None) } else { s.parse::<u32>().ok().filter(|v| (1..=30_000).contains(v)).map(Some) }
        };
        if let Some(v) = first.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()).filter(|v| (1.0..=1600.0).contains(v)) {
            a.scale = v / 100.0;
            rest = tail.trim_start();
        } else if let Some((w, h)) = first.split_once('x').and_then(|(w, h)| Some((side(w)?, side(h)?))) {
            if w.is_some() || h.is_some() {
                (a.width, a.height) = (w, h);
                rest = tail.trim_start();
            }
        }
    }
    let (base, ext) = rest.rsplit_once('.')?;
    let ext = ext.trim().to_ascii_lowercase();
    let digits = ext.trim_end_matches('%');
    let split = digits.find(|c: char| c.is_ascii_digit()).unwrap_or(digits.len());
    let (kind, number) = digits.split_at(split);
    let number: Option<u32> = if number.is_empty() { None } else { Some(number.parse().ok()?) };
    a.format = match (kind, number) {
        ("png", Some(8)) => "png-8",
        ("png", None | Some(24 | 32)) => "png-24",
        ("jpg" | "jpeg", n) => {
            // One digit is a scale from 1 to 10, and two digits are percent.
            a.quality = match n {
                None => 80,
                Some(n @ 1..=10) => n as u8 * 10,
                Some(n @ 11..=100) => n as u8,
                _ => return None,
            };
            "jpeg"
        }
        ("gif", None) => "gif",
        ("webp", None) => "webp",
        _ => return None,
    };
    a.name = base.trim().to_string();
    (!a.name.is_empty()).then_some(a)
}

/// The size of an asset. A missing side keeps the proportions.
fn asset_size(a: &Asset, w: u32, h: u32) -> (u32, u32) {
    let ratio = w as f64 / h as f64;
    let side = |v: f64| (v.round() as u32).clamp(1, 30_000);
    match (a.width, a.height) {
        (Some(x), Some(y)) => (x, y),
        (Some(x), None) => (x, side(x as f64 / ratio)),
        (None, Some(y)) => (side(y as f64 * ratio), y),
        _ => (side(w as f64 * a.scale as f64), side(h as f64 * a.scale as f64)),
    }
}

/// The visible pixels of a layer, without the empty border.
fn layer_pixels(session: &StudioSession, i: usize) -> Option<(Surface, (u32, u32))> {
    let layer = session.doc.layers.get(i)?;
    let s = draw_layer(session, layer);
    let (x0, y0, x1, y1) = bounds(&s)?;
    Some((crop(&s, (x0, y0, x1 - x0, y1 - y0)), (x0, y0)))
}

fn has_picture(kind: LayerKind) -> bool {
    !matches!(kind, LayerKind::Group | LayerKind::Adjustment)
}

pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    match id {
        "file.export.assets" => export_assets(session, p.required_str("dir")?),
        "file.export.favicons" => favicons(session, p.required_str("dir")?, p.str_or("name", "")?),
        "file.export.spriteSheet" => {
            p.str("path")?;
            let path = session.output_path(params, "sprites.png");
            sprite_sheet(session, &path, p.u32("padding", 2, 0..=256)?, p.u32("maxWidth", 2048, 16..=16_384)?)
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

fn export_assets(session: &StudioSession, dir: &str) -> Result<Value, String> {
    let (mut used, mut made, mut skipped) = (HashSet::new(), Vec::new(), Vec::new());
    for (i, layer) in session.doc.layers.iter().enumerate() {
        let name = layer_name(layer);
        let assets = parse_name(&name);
        if assets.is_empty() {
            continue;
        }
        let picture = if has_picture(layer.kind) { layer_pixels(session, i) } else { None };
        let Some((pixels, _)) = picture else {
            skipped.push(json!({"layer": name, "reason": if has_picture(layer.kind) { "The layer has no visible pixels" } else { "Groups and adjustments cannot become assets" }}));
            continue;
        };
        for a in assets {
            let (w, h) = asset_size(&a, pixels.w, pixels.h);
            if w as u64 * h as u64 > 400_000_000 {
                return Err(format!("The asset \"{}\" is too large", a.name));
            }
            let s = if (w, h) == (pixels.w, pixels.h) { pixels.clone() } else { scale::resize(&pixels, w, h, Kernel::Lanczos) };
            let (bytes, ext) = encode_file(&s, a.format, a.quality)?;
            // `@2x` is part of the usual names for screens with a high resolution.
            let safe: Vec<String> = a.name.split('@').map(|n| n.to_string()).collect();
            let mut file = file_name(&safe.join("_at_"), &mut used).replace("_at_", "@");
            file.push('.');
            file.push_str(ext);
            made.push((file, bytes, w, h, name.clone()));
        }
    }
    if made.is_empty() {
        return Err("No layer has the name of a file, for example `icon.png` or `200% hero.jpg80`".into());
    }
    let root = session.io.create_dir_all(dir)?;
    let mut files = Vec::new();
    for (file, bytes, w, h, layer) in made {
        let path = session.io.write(root.join(&file), &bytes)?;
        files.push(json!({"path": path.display().to_string(), "layer": layer, "w": w, "h": h, "bytes": bytes.len()}));
    }
    Ok(json!({"ok": true, "count": files.len(), "files": files, "skipped": skipped}))
}

/// Puts a picture in the center of a square without a change of its proportions.
fn square(s: &Surface, size: u32) -> Surface {
    let (w, h) = scale::fit(s.w, s.h, s.w.max(s.h));
    let factor = size as f64 / w.max(h).max(1) as f64;
    let side = |v: u32| ((v as f64 * factor).round() as u32).clamp(1, size);
    let small = scale::resize(s, side(w), side(h), Kernel::Lanczos);
    let (ox, oy) = ((size - small.w) / 2, (size - small.h) / 2);
    let mut out = Surface::new(size, size, Rgba8::transparent());
    for y in 0..small.h {
        for x in 0..small.w {
            out.set_pixel(x + ox, y + oy, small.get_pixel(x, y));
        }
    }
    out
}

/// The document as an ICO file in sRGB. It has all usual sizes that are not larger than the
/// document.
pub fn encode_ico(session: &StudioSession) -> Result<Vec<u8>, String> {
    let mut flat = session.composite_output();
    crate::studio5::color::to_srgb(session, &mut flat)?;
    let largest = flat.w.max(flat.h);
    let mut list = Vec::new();
    for size in [16u32, 24, 32, 48, 64, 128, 256] {
        if size == 16 || size <= largest {
            list.push((size, png::encode_surface(&square(&flat, size), Effort::Best, Vec::new())?));
        }
    }
    Ok(write_ico(&list))
}

/// An ICO file with one PNG picture for each size.
pub fn write_ico(pictures: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    [0u16, 1, pictures.len() as u16].iter().for_each(|v| out.u16le(*v));
    let mut at = 6 + 16 * pictures.len();
    for (size, bytes) in pictures {
        // The value 0 stands for 256 pixels.
        let side = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[side, side, 0, 0]);
        out.u16le(1);
        out.u16le(32);
        out.u32le(bytes.len() as u32);
        out.u32le(at as u32);
        at += bytes.len();
    }
    pictures.iter().for_each(|p| out.extend_from_slice(&p.1));
    out
}

fn favicons(session: &StudioSession, dir: &str, name: &str) -> Result<Value, String> {
    let flat = session.composite_output();
    let png = |size: u32| png::encode_surface(&square(&flat, size), Effort::Best, Vec::new());
    let ico: Vec<(u32, Vec<u8>)> = [16, 32, 48].into_iter().map(|s| Ok((s, png(s)?))).collect::<Result<_, String>>()?;
    let mut files = vec![("favicon.ico", write_ico(&ico))];
    for (file, size) in
        [("favicon-16x16.png", 16), ("favicon-32x32.png", 32), ("apple-touch-icon.png", 180), ("icon-192.png", 192), ("icon-512.png", 512)]
    {
        files.push((file, png(size)?));
    }
    let title = if name.trim().is_empty() { session.title.as_str() } else { name };
    let icon = |size: u32| json!({"src": format!("icon-{size}.png"), "sizes": format!("{size}x{size}"), "type": "image/png"});
    let manifest = json!({"name": title, "icons": [icon(192), icon(512)], "display": "standalone"});
    files.push(("site.webmanifest", serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?));
    let tags = "<link rel=\"icon\" href=\"favicon.ico\" sizes=\"any\">\n<link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"favicon-32x32.png\">\n<link rel=\"icon\" type=\"image/png\" sizes=\"16x16\" href=\"favicon-16x16.png\">\n<link rel=\"apple-touch-icon\" href=\"apple-touch-icon.png\">\n<link rel=\"manifest\" href=\"site.webmanifest\">\n";
    files.push(("favicon-tags.html", tags.as_bytes().to_vec()));
    let root = session.io.create_dir_all(dir)?;
    let mut written = Vec::new();
    for (file, bytes) in &files {
        written.push(session.io.write(root.join(file), bytes)?.display().to_string());
    }
    Ok(json!({"ok": true, "count": written.len(), "files": written, "html": tags}))
}

fn sprite_sheet(session: &StudioSession, path: &std::path::Path, padding: u32, max_width: u32) -> Result<Value, String> {
    let mut sprites = Vec::new();
    for (i, layer) in session.doc.layers.iter().enumerate() {
        if layer.flags.visible && has_picture(layer.kind) {
            if let Some((s, at)) = layer_pixels(session, i) {
                sprites.push((layer_name(layer), s, at));
            }
        }
    }
    if sprites.is_empty() {
        return Err("The document has no visible layer with pixels".into());
    }
    // Rows with the tallest sprites first leave little empty space.
    let mut order: Vec<usize> = (0..sprites.len()).collect();
    order.sort_by_key(|i| (std::cmp::Reverse(sprites[*i].1.h), *i));
    let mut places = vec![(0u32, 0u32); sprites.len()];
    let (mut x, mut y, mut row, mut width) = (padding, padding, 0u32, 0u32);
    for i in order {
        let s = &sprites[i].1;
        if x > padding && x + s.w + padding > max_width {
            (x, y, row) = (padding, y + row + padding, 0);
        }
        places[i] = (x, y);
        x += s.w + padding;
        (width, row) = (width.max(x), row.max(s.h));
    }
    let height = y + row + padding;
    if width > 30_000 || height > 30_000 || width as u64 * height as u64 > 400_000_000 {
        return Err("The sprite sheet is too large".into());
    }
    let mut sheet = Surface::new(width, height, Rgba8::transparent());
    let mut frames = Vec::new();
    for ((name, s, at), (px, py)) in sprites.iter().zip(&places) {
        for sy in 0..s.h {
            for sx in 0..s.w {
                sheet.set_pixel(px + sx, py + sy, s.get_pixel(sx, sy));
            }
        }
        frames.push(json!({"filename": name, "frame": {"x": px, "y": py, "w": s.w, "h": s.h}, "rotated": false, "trimmed": true,
            "spriteSourceSize": {"x": at.0, "y": at.1, "w": s.w, "h": s.h}, "sourceSize": {"w": session.doc.w, "h": session.doc.h}}));
    }
    let image = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let list = json!({"frames": frames, "meta": {"image": image, "format": "RGBA8888", "size": {"w": width, "h": height}, "scale": "1"}});
    let bytes = png::encode_surface(&sheet, Effort::Best, Vec::new())?;
    let text = serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?;
    let written = session.io.write(path, &bytes)?;
    let data = session.io.write(path.with_extension("json"), &text)?;
    Ok(
        json!({"ok": true, "path": written.display().to_string(), "json": data.display().to_string(), "count": sprites.len(), "w": width, "h": height, "bytes": bytes.len()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_names_follow_the_asset_rules() {
        let one = |n: &str| parse_name(n).pop().unwrap();
        assert_eq!((one("icon.png").name, one("icon.png").format), ("icon".to_string(), "png-24"));
        let a = one("200% hero.jpg80");
        assert_eq!((a.scale, a.quality, a.format), (2.0, 80, "jpeg"));
        assert_eq!(one("hero.jpg8").quality, 80);
        assert_eq!(one("hero.jpg85%").quality, 85);
        let list = parse_name("48x48 app.png + 200% app@2x.png8, ?x64 my file.webp");
        assert_eq!(list.len(), 3);
        assert_eq!((list[0].width, list[0].height), (Some(48), Some(48)));
        assert_eq!((list[1].name.as_str(), list[1].format), ("app@2x", "png-8"));
        assert_eq!((list[2].name.as_str(), list[2].width, list[2].height), ("my file", None, Some(64)));
        assert_eq!(asset_size(&list[2], 200, 100), (128, 64));
        for bad in ["Layer 1", "v1.2", ".png", "a.jpg0", "a.jpg101", "a.png16", "", "+,+", "\u{1F600}.exe"] {
            assert!(parse_name(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn assets_icons_and_sprites_are_readable_files() {
        let dir = std::env::temp_dir().join(format!("rc-formats-assets-{}", std::process::id()));
        let mut s = StudioSession::new_blank("Site <1>", 40, 20, Rgba8::new(200, 30, 40, 255));
        s.doc.layers[0].name = b"50% ../logo.png + logo@2x.jpg90".to_vec();
        let out = s.dispatch("file.export.assets", &json!({"dir": dir.display().to_string()})).unwrap();
        assert_eq!((out["count"].as_u64(), out["files"][0]["w"].as_u64()), (Some(2), Some(20)));
        for f in out["files"].as_array().unwrap() {
            let path = std::path::PathBuf::from(f["path"].as_str().unwrap());
            assert!(!path.to_string_lossy().contains(".."));
            assert_eq!(image::open(&path).unwrap().width() as u64, f["w"].as_u64().unwrap());
        }
        let out = s.dispatch("file.export.favicons", &json!({"dir": dir.display().to_string()})).unwrap();
        assert_eq!(out["count"].as_u64(), Some(8));
        let ico = image::open(dir.join("favicon.ico")).unwrap();
        assert_eq!((ico.width(), ico.height()), (48, 48));
        let out = s.dispatch("file.export.spriteSheet", &json!({"path": dir.join("s.png").display().to_string()})).unwrap();
        assert_eq!((out["w"].as_u64(), out["h"].as_u64()), (Some(44), Some(24)));
        let list: Value = serde_json::from_slice(&std::fs::read(dir.join("s.json")).unwrap()).unwrap();
        assert_eq!(list["frames"][0]["frame"], json!({"x": 2, "y": 2, "w": 40, "h": 20}));
        assert!(s.dispatch("file.export.assets", &json!({})).unwrap_err().contains("dir"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
