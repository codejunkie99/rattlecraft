//! Measures the speed of the engine with a large document.
//!
//! ```text
//! cargo run --release --example bench
//! cargo run --release --example bench -- --json --size 1920x1080 --repeats 3
//! cargo run --release --example bench -- --write bench.psd
//! ```
//!
//! The document has 20 layers. The default run takes less than one minute: after
//! [`TIME_LIMIT`], each case that is left runs only one time. The column "runs" shows this.
//!
//! `--write` only writes the document. `tools/benchmark/photoshop.jsx` times the same operations with this file in Adobe
//! Photoshop. See `docs/BENCHMARK.md`.

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rattlecraft_engine::rt_core::color::{BitDepth, BlendMode, Rgba8};
use rattlecraft_engine::rt_core::doc::{AdjustmentParams, Layer, LayerKind};
use rattlecraft_engine::rt_core::raster::{Mask8, Surface};
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::SaveRequest;
use rattlecraft_engine::studio5::compositor;
use rattlecraft_engine::studio5::stylus::brush::Brush;
use rattlecraft_engine::studio5::stylus::pen::PenSample;
use rattlecraft_engine::studio5::stylus::stroke::{StrokeOptions, paint_stroke};
use rayon::prelude::*;
use serde_json::{Value, json};

const TIME_LIMIT: Duration = Duration::from_secs(40);
/// A slow case stops after this time, also when it has fewer runs than the others.
const CASE_LIMIT: Duration = Duration::from_secs(5);

/// A picture with soft waves and noise. A picture that is not opaque is an ellipse with a
/// soft edge, so it has opaque, soft and empty parts like a real layer.
fn picture(w: u32, h: u32, seed: u32, opaque: bool) -> Surface {
    let mut s = Surface::new(w, h, Rgba8::transparent());
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let wave: Vec<f32> = (0..w).map(|x| (x as f32 * 0.013 + seed as f32).sin() * 50.0).collect();
    s.data.par_chunks_mut(w as usize * 4).enumerate().for_each(|(y, row)| {
        let mut n = (seed.wrapping_mul(0x9E37_79B9) ^ (y as u32 + 1).wrapping_mul(0x85EB_CA6B)) | 1;
        let v = (y as f32 - cy) / cy;
        let soft = (y as f32 * 0.017 + seed as f32).cos() * 40.0;
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            n ^= n << 13;
            n ^= n >> 17;
            n ^= n << 5;
            let grain = (n >> 28) as f32;
            let u = (x as f32 - cx) / cx;
            let alpha = if opaque { 1.0 } else { ((1.0 - u * u - v * v) * 8.0).clamp(0.0, 1.0) };
            let light = wave[x] + soft + grain;
            let base = [120.0 + seed as f32 * 3.0, 130.0, 150.0 - seed as f32 * 3.0];
            for (o, b) in p.iter_mut().zip(base) {
                *o = (b + light).clamp(0.0, 255.0) as u8;
            }
            p[3] = (alpha * 255.0) as u8;
        }
    });
    s
}

/// A mask with a gradient from left to right.
fn mask(w: u32, h: u32) -> Mask8 {
    let mut m = Mask8::new(w, h, 255);
    for row in m.data.chunks_exact_mut(w as usize) {
        for (x, v) in row.iter_mut().enumerate() {
            *v = (x * 510 / w as usize).min(255) as u8;
        }
    }
    m
}

/// 20 layers: a background, 12 pictures, 3 groups and 4 adjustment layers. 3 pictures have a
/// mask, 2 are clipped to the picture below, and 3 have a layer style.
fn document(w: u32, h: u32) -> StudioSession {
    let mut s = StudioSession::new_blank("Bench", w, h, Rgba8::white());
    s.doc.layers[0].pixels = picture(w, h, 0, true);
    let modes = [BlendMode::Normal, BlendMode::Multiply, BlendMode::Screen, BlendMode::Overlay, BlendMode::SoftLight];
    let mut parent = 0;
    for i in 1..20u32 {
        let name = format!("Layer {i}");
        let mut l = match i {
            5 | 10 | 15 => {
                let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
                l.kind = LayerKind::Group;
                l.has_pixels = false;
                l.opacity = 230;
                l.blend = if i == 5 { BlendMode::PassThrough } else { BlendMode::Normal };
                l
            }
            4 => Layer::new_adjustment(
                0,
                name.as_bytes(),
                AdjustmentParams::Levels { in_black: 10, in_white: 240, gamma_x100: 110, out_black: 0, out_white: 255 },
            ),
            9 => {
                Layer::new_adjustment(0, name.as_bytes(), AdjustmentParams::HueSaturation { hue: 12, saturation: 15, lightness: 0, colorize: false })
            }
            14 => Layer::new_adjustment(0, name.as_bytes(), AdjustmentParams::BrightnessContrast { brightness: 8, contrast: 12 }),
            19 => Layer::new_adjustment(0, name.as_bytes(), AdjustmentParams::Vibrance { vibrance: 25, saturation: 5 }),
            _ => {
                // The pictures have 50 % to 100 % of the canvas size.
                let part = 100 - (i * 7) % 50;
                let (lw, lh) = (w * part / 100, h * part / 100);
                let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
                l.pixels = picture(lw, lh, i, false);
                (l.offset_x, l.offset_y) = (((w - lw) * (i % 3) / 2) as i32, ((h - lh) * (i % 2)) as i32);
                l.blend = modes[i as usize % modes.len()];
                l.opacity = 255 - (i % 4) as u8 * 20;
                l
            }
        };
        l.flags.clipped = matches!(i, 3 | 8);
        if matches!(i, 2 | 7 | 12) {
            l.has_mask = true;
            l.mask = mask(w, h);
        }
        match i {
            1 => (l.effects.drop_shadow_on, l.effects.stroke_on) = (true, true),
            6 => l.effects.outer_glow_on = true,
            11 => (l.effects.drop_shadow_on, l.effects.color_overlay_on) = (true, true),
            _ => {}
        }
        // The last adjustment layer is above all groups.
        let group = l.kind == LayerKind::Group;
        l.parent_id = if group || i == 19 { 0 } else { parent };
        let at = s.doc.add_layer(l);
        if group {
            parent = s.doc.layers[at].id;
        }
    }
    // The commands change the first picture.
    s.doc.active_layer = 1;
    s
}

fn time<T>(f: impl FnOnce() -> T) -> Duration {
    let start = Instant::now();
    let out = black_box(f());
    let t = start.elapsed();
    drop(out);
    t
}

struct Case {
    name: &'static str,
    /// The times of all runs in milliseconds, in rising order.
    runs: Vec<f64>,
}

impl Case {
    fn median(&self) -> f64 {
        self.runs[self.runs.len() / 2]
    }
}

struct Bench {
    session: StudioSession,
    repeats: usize,
    start: Instant,
    cases: Vec<Case>,
}

impl Bench {
    /// Runs one case. `run` gives the time that counts, so it can prepare and clean up.
    fn case(&mut self, name: &'static str, mut run: impl FnMut(&mut StudioSession) -> Result<Duration, String>) -> Result<(), String> {
        let first = Instant::now();
        let mut runs = Vec::new();
        while runs.len() < self.repeats {
            runs.push(run(&mut self.session).map_err(|e| format!("{name}: {e}"))?.as_secs_f64() * 1000.0);
            if first.elapsed() > CASE_LIMIT || self.start.elapsed() > TIME_LIMIT {
                break;
            }
        }
        runs.sort_by(f64::total_cmp);
        self.cases.push(Case { name, runs });
        Ok(())
    }

    /// A command that changes the document. The undo step after it does not count.
    fn command(&mut self, name: &'static str, id: &str, params: Value) -> Result<(), String> {
        self.case(name, |s| {
            let mut result = Ok(Value::Null);
            let t = time(|| result = s.dispatch(id, &params));
            result?;
            s.undo();
            Ok(t)
        })
    }
}

fn encode(s: &StudioSession, ext: &str) -> Result<Vec<u8>, String> {
    s.encode_document(&SaveRequest { ext, quality: 90, scale_pct: 100, params: &Value::Null })
}

fn measure(b: &mut Bench) -> Result<(), String> {
    let (w, h) = (b.session.doc.w, b.session.doc.h);
    b.case("Composite, empty cache", |s| {
        s.v5.compositor.cache.clear();
        Ok(time(|| compositor::composite_output(s)))
    })?;
    let mut x = 0;
    b.case("Composite after a change of 20 x 20 pixels", |s| {
        x = (x + 40) % 500;
        for i in 0..400 {
            s.doc.layers[1].pixels.set_pixel(x + i % 20, 300 + i / 20, Rgba8::black());
        }
        Ok(time(|| compositor::composite_output(s)))
    })?;
    b.case("Composite of 256 x 256 pixels, empty cache", |s| {
        s.v5.compositor.cache.clear();
        Ok(time(|| compositor::composite_region(s, w as i32 / 2 - 128, h as i32 / 2 - 128, 256, 256)))
    })?;
    b.session.bit_depth = BitDepth::U16;
    b.case("Composite with 16 bits per channel, empty cache", |s| {
        s.v5.compositor.cache.clear();
        Ok(time(|| compositor::composite_output_deep(s)))
    })?;
    b.session.bit_depth = BitDepth::U8;
    b.session.v5.compositor.cache.clear();

    let mut brush = Brush::default();
    brush.size = 100.0;
    let brush = Arc::new(brush);
    let samples: Vec<PenSample> = (0..200)
        .map(|i| {
            let t = i as f32 / 199.0;
            let mut p = PenSample::default();
            (p.x, p.y) = (w as f32 * (0.1 + 0.8 * t), h as f32 * (0.5 + 0.3 * (t * 12.0).sin()));
            (p.pressure, p.time) = (Some(0.4 + 0.5 * t), i as f64 * 8.0);
            p
        })
        .collect();
    b.case("Brush stroke, 200 points, size 100", |s| {
        let mut result = Ok(());
        let t = time(|| result = paint_stroke(s, brush.clone(), StrokeOptions::default(), &samples).map(|_| ()));
        result?;
        s.undo();
        Ok(t)
    })?;
    b.command("Gaussian blur, radius 20", "filter.blur.gaussianBlur", json!({"radius": 20}))?;
    b.command("Unsharp mask, radius 2", "filter.sharpen.unsharpMask", json!({"amount": 100, "radius": 2, "threshold": 0}))?;
    b.command("Image size to 50 %", "image.imageSize", json!({"width": w / 2, "height": h / 2}))?;
    b.command("Flatten image", "layer.flattenImage", json!({}))?;

    b.session.dispatch("filter.blur.gaussianBlur", &json!({"radius": 3}))?;
    b.case("Undo of a filter", |s| {
        let t = time(|| s.undo());
        s.redo();
        Ok(t)
    })?;
    b.case("Redo of a filter", |s| {
        s.undo();
        Ok(time(|| s.redo()))
    })?;
    b.session.undo();

    let mut file = Vec::new();
    b.case("Project save", |s| {
        let mut result = Ok(Vec::new());
        let t = time(|| result = encode(s, "rcraft"));
        file = result?;
        Ok(t)
    })?;
    let mut other = StudioSession::new_blank("Open", 1, 1, Rgba8::white());
    b.case("Project open", |_| {
        let mut result = Ok(());
        let t = time(|| result = other.open_bytes("bench.rcraft", &file, None));
        result.map(|_| t)
    })?;
    drop(file);
    // These cases include the disk, because another program cannot leave it out.
    let folder = std::env::temp_dir().join(format!("rattlecraft-bench-{}", std::process::id()));
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let psd = folder.join("bench.psd");
    for (name, path) in [("PSD save", psd.clone()), ("PNG export", folder.join("bench.png"))] {
        let ext = if name == "PSD save" { "psd" } else { "png" };
        b.case(name, |s| {
            // The export includes the composite, so it starts without finished tiles.
            s.v5.compositor.cache.clear();
            let mut result = Ok(());
            let t = time(|| result = encode(s, ext).and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string())));
            result.map(|_| t)
        })?;
    }
    b.case("PSD open", |_| {
        let mut result = Ok(());
        let t = time(|| result = std::fs::read(&psd).map_err(|e| e.to_string()).and_then(|bytes| other.open_bytes("bench.psd", &bytes, None)));
        result.map(|_| t)
    })?;
    let _ = std::fs::remove_dir_all(folder);
    Ok(())
}

fn main() -> Result<(), String> {
    let usage = "Use: bench [--json] [--size <width>x<height>] [--repeats <number>] [--write <file.psd>]";
    let (mut as_json, mut size, mut repeats) = (false, (3840u32, 2160u32), 5usize);
    let mut write = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--json" => as_json = true,
            "--size" => {
                let v = args.next().ok_or(usage)?;
                let (w, h) = v.split_once('x').ok_or(usage)?;
                size = (w.parse().map_err(|_| usage)?, h.parse().map_err(|_| usage)?);
            }
            "--repeats" => repeats = args.next().and_then(|v| v.parse().ok()).ok_or(usage)?,
            "--write" => write = Some(args.next().ok_or(usage)?),
            _ => return Err(usage.into()),
        }
    }
    if size.0 < 640 || size.1 < 480 || size.0 > 16384 || size.1 > 16384 || !(1..=100).contains(&repeats) {
        return Err("The size must be between 640x480 and 16384x16384, and the number of repeats between 1 and 100".into());
    }
    let start = Instant::now();
    let session = document(size.0, size.1);
    let layers = session.doc.layers.len();
    if let Some(path) = write {
        let bytes = encode(&session, "psd")?;
        std::fs::write(&path, &bytes).map_err(|e| format!("Cannot write {path}: {e}"))?;
        println!("{path}: {} x {} pixels, {layers} layers, {} bytes", size.0, size.1, bytes.len());
        return Ok(());
    }
    let mut b = Bench { session, repeats, start, cases: Vec::new() };
    measure(&mut b)?;
    let (threads, total) = (rayon::current_num_threads(), start.elapsed().as_secs_f64());
    if as_json {
        let cases: Vec<Value> =
            b.cases.iter().map(|c| json!({"name": c.name, "medianMs": c.median(), "minMs": c.runs[0], "runs": c.runs.len()})).collect();
        let out = json!({"program": concat!("RattleCraft ", env!("CARGO_PKG_VERSION")), "width": size.0, "height": size.1, "layers": layers, "threads": threads, "cases": cases, "totalSeconds": total});
        println!("{out:#}");
        return Ok(());
    }
    println!("{} x {} pixels, {layers} layers, {threads} threads", size.0, size.1);
    println!("{:<50} {:>12} {:>12} {:>5}", "Case", "Median (ms)", "Min (ms)", "Runs");
    for c in &b.cases {
        println!("{:<50} {:>12.1} {:>12.1} {:>5}", c.name, c.median(), c.runs[0], c.runs.len());
    }
    println!("Total time: {total:.1} s");
    Ok(())
}
