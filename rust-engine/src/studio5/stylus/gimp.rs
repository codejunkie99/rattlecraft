//! GIMP brushes: bitmaps (`.gbr`), animated bitmaps (`.gih`) and parametric brushes (`.vbr`).

use std::sync::Arc;

use super::brush::{Brush, MAX_SIZE, SampledTip, Tip, TipRank, TipSelect};
use super::commands::Imported;
use super::tip::{MAX_SIDE, TipImage};

/// Reads a GIMP brush. The result is `None` if the data has a different format.
pub fn read(bytes: &[u8], name: &str) -> Result<Option<Imported>, String> {
    let mut warnings = Vec::new();
    let brush = if bytes.starts_with(b"GIMP-VBR") {
        parametric(bytes)?
    } else if bytes.starts_with(&[0, 0]) {
        let mut at = 0;
        let c = bitmap(bytes, &mut at)?;
        if c.color {
            warnings.push("The colors of the brush are not used, only its transparency".to_string());
        }
        sampled(&c.name, c.spacing, vec![c.image], Vec::new())
    } else if let Some((title, count, ranks, start)) = pipe_header(bytes) {
        let (mut at, mut images, mut spacing, mut color) = (start, Vec::new(), None, false);
        for i in 0..count {
            let c = bitmap(bytes, &mut at).map_err(|e| format!("Image {}: {e}", i + 1))?;
            spacing.get_or_insert(c.spacing);
            color |= c.color;
            images.push(c.image);
        }
        if color {
            warnings.push("The colors of the brush are not used, only its transparency".to_string());
        }
        sampled(&title, spacing.unwrap_or(25.0), same_size(images)?, ranks)
    } else {
        return Ok(None);
    };
    let brush = Brush { name: if brush.name.is_empty() { name.to_string() } else { brush.name.clone() }, ..brush };
    brush.validate()?;
    Ok(Some(Imported { brushes: vec![(None, brush)], warnings }))
}

fn sampled(name: &str, spacing: f32, images: Vec<TipImage>, ranks: Vec<TipRank>) -> Brush {
    let size = images.iter().map(TipImage::side).max().unwrap_or(1) as f32;
    let tip = Tip::Sampled(SampledTip { images: images.into_iter().map(Arc::new).collect(), ranks });
    Brush { name: name.chars().take(255).collect(), tip, size: size.min(MAX_SIZE), spacing: spacing.clamp(1.0, 1000.0), ..Brush::default() }
}

/// The size of the brush is the longer side of the image. All images get the same size, so that
/// a small image stays small.
fn same_size(images: Vec<TipImage>) -> Result<Vec<TipImage>, String> {
    let (w, h) = images.iter().fold((1, 1), |(w, h), i| (w.max(i.width()), h.max(i.height())));
    images
        .into_iter()
        .map(|i| {
            if (i.width(), i.height()) == (w, h) {
                return Ok(i);
            }
            let (ox, oy, iw) = (((w - i.width()) / 2) as usize, ((h - i.height()) / 2) as usize, i.width() as usize);
            let mut data = vec![0u8; w as usize * h as usize];
            for (y, row) in i.to_vec8().chunks_exact(iw).enumerate() {
                let at = (y + oy) * w as usize + ox;
                data[at..at + iw].copy_from_slice(row);
            }
            TipImage::new8(w, h, data)
        })
        .collect()
}

struct Bitmap {
    name: String,
    spacing: f32,
    image: TipImage,
    color: bool,
}

fn bitmap(bytes: &[u8], at: &mut usize) -> Result<Bitmap, String> {
    const END: &str = "The brush file ends too early";
    let d = bytes.get(*at..).ok_or(END)?;
    let word = |i: usize| -> Result<u32, String> {
        d.get(i * 4..i * 4 + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| END.to_string())
    };
    let (header, version, w, h, depth) = (word(0)? as usize, word(1)?, word(2)?, word(3)?, word(4)? as usize);
    let fixed = match version {
        1 => 20,
        2 => 28,
        v => return Err(format!("Unsupported GIMP brush version {v}")),
    };
    if version == 2 && d.get(20..24) != Some(b"GIMP") {
        return Err("The file is not a GIMP brush".into());
    }
    if header < fixed || w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || !matches!(depth, 1 | 4) {
        return Err("The header of the GIMP brush is damaged".into());
    }
    let spacing = if version == 2 { word(6)? as f32 } else { 25.0 };
    let name = String::from_utf8_lossy(d.get(fixed..header).ok_or(END)?).trim_end_matches('\0').to_string();
    let len = w as usize * h as usize * depth;
    let pixels = d.get(header..header + len).ok_or(END)?;
    *at += header + len;
    let data = if depth == 1 { pixels.to_vec() } else { pixels.chunks_exact(4).map(|p| p[3]).collect() };
    Ok(Bitmap { name, spacing, image: TipImage::new8(w, h, data)?, color: depth == 4 })
}

/// The name, the number of images, the rules for the selection and the start of the images.
fn pipe_header(bytes: &[u8]) -> Option<(String, usize, Vec<TipRank>, usize)> {
    let head = &bytes[..bytes.len().min(8192)];
    let first = head.iter().position(|b| *b == b'\n')?;
    let second = first + 1 + head[first + 1..].iter().position(|b| *b == b'\n')?;
    let title = std::str::from_utf8(&head[..first]).ok()?.trim().to_string();
    let line = std::str::from_utf8(&head[first + 1..second]).ok()?;
    let mut words = line.split_whitespace();
    let count: usize = words.next()?.parse().ok().filter(|n| (1..=4096).contains(n))?;
    let (mut dim, mut counts, mut rules) = (1usize, [0u32; 4], [TipSelect::Random; 4]);
    for w in words {
        let (key, value) = w.split_once(':')?;
        let slot = |k: &str| k.parse::<usize>().ok().filter(|i| *i < 4);
        if key == "dim" {
            dim = value.parse().ok().filter(|d| (1..=4).contains(d))?;
        } else if let Some(i) = key.strip_prefix("rank").and_then(slot) {
            counts[i] = value.parse().ok()?;
        } else if let Some(i) = key.strip_prefix("sel").and_then(slot) {
            rules[i] = match value {
                "incremental" => TipSelect::Incremental,
                "angular" => TipSelect::Angular,
                "velocity" => TipSelect::Velocity,
                "pressure" => TipSelect::Pressure,
                "xtilt" => TipSelect::TiltX,
                "ytilt" => TipSelect::TiltY,
                _ => TipSelect::Random,
            };
        }
    }
    let mut ranks: Vec<TipRank> = (0..dim).filter(|i| counts[*i] > 0).map(|i| TipRank { count: counts[i].min(4096), select: rules[i] }).collect();
    if ranks.is_empty() {
        ranks.push(TipRank { count: count as u32, select: rules[0] });
    }
    Some((title, count, ranks, second + 1))
}

fn parametric(bytes: &[u8]) -> Result<Brush, String> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(65536)]);
    let mut lines = text.lines().map(str::trim);
    let mut next = |what: &str| lines.next().map(str::to_string).ok_or_else(|| format!("The brush file has no {what}"));
    next("header")?;
    let version = next("version")?;
    let new = match version.as_str() {
        "1.0" => false,
        "1.5" => true,
        v => return Err(format!("Unsupported VBR version `{v}`")),
    };
    let name = next("name")?;
    let form = if new { next("shape")? } else { "circle".into() };
    if !matches!(form.as_str(), "circle" | "square" | "diamond") {
        return Err(format!("Unknown brush shape `{form}`"));
    }
    let mut number = |what: &str| -> Result<f32, String> {
        next(what)?.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("The {what} of the brush is not a number"))
    };
    let spacing = number("spacing")?.clamp(1.0, 1000.0);
    let radius = number("radius")?.clamp(0.1, MAX_SIZE / 2.0);
    let spikes = if new { number("number of spikes")?.clamp(2.0, 20.0).round() } else { 2.0 };
    let hardness = number("hardness")?.clamp(0.0, 1.0);
    let aspect = number("aspect ratio")?.clamp(1.0, 1000.0);
    let angle = number("angle")?.rem_euclid(360.0);
    let side = ((radius * 2.0).ceil() as u32).clamp(65, 513);
    let exponent = if hardness >= 0.9999 { 1.0e6 } else { 0.4 / (1.0 - hardness) };
    let sector = std::f32::consts::TAU / spikes;
    let image = TipImage::from_fn(side, side, |x, y| {
        let c = side as f32 / 2.0;
        let (mut u, mut v) = ((x - c) / c, (y - c) / c);
        if spikes > 2.0 {
            // Each spike is the same sector around its own axis.
            let a = v.atan2(u);
            let a = a - (a / sector).round() * sector;
            let r = u.hypot(v);
            (u, v) = (r * a.cos(), r * a.sin());
        }
        v *= aspect;
        let d = match form.as_str() {
            "square" => u.abs().max(v.abs()),
            "diamond" => u.abs() + v.abs(),
            _ => u.hypot(v),
        };
        if d >= 1.0 {
            return 0.0;
        }
        let t = d.powf(exponent);
        if t < 0.5 { 1.0 - 2.0 * t * t } else { 2.0 * (1.0 - t) * (1.0 - t) }
    });
    let tip = Tip::Sampled(SampledTip { images: vec![Arc::new(image)], ranks: Vec::new() });
    Ok(Brush { name: name.chars().take(255).collect(), tip, size: (radius * 2.0).clamp(0.1, MAX_SIZE), spacing, angle, ..Brush::default() })
}
