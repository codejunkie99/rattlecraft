//! Measurements for the documentation. They run only on request:
//! `cargo test --release --lib studio5::project::bench -- --ignored --nocapture`

use std::time::Instant;

use serde_json::json;

use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Layer;
use crate::session::StudioSession;

/// 10 layers of 1920x1080 with noise in the lower half, so that a file is not only empty data.
fn session() -> StudioSession {
    let (w, h) = (1920u32, 1080u32);
    let mut s = StudioSession::new_blank("Bench.rcraft", w, h, Rgba8::white());
    for i in 1..10u32 {
        let mut l = Layer::new_raster(i + 1, format!("Layer {i}").as_bytes(), w, h, Rgba8::transparent());
        let mut v = 0x9E37_79B9u32.wrapping_mul(i);
        for px in l.pixels.data[(w * h * 2) as usize..].chunks_exact_mut(4) {
            v ^= v << 13;
            v ^= v >> 17;
            v ^= v << 5;
            px.copy_from_slice(&[(v >> 24) as u8 / 8 + 90, (v >> 16) as u8 / 8 + 60, (v >> 8) as u8 / 8, 200]);
        }
        s.doc.add_layer(l);
    }
    s
}

/// The median time of 7 runs in milliseconds.
fn median(mut f: impl FnMut() -> f64) -> f64 {
    let mut t: Vec<f64> = (0..7).map(|_| f()).collect();
    t.sort_by(f64::total_cmp);
    t[3]
}

fn ms(f: impl FnOnce()) -> f64 {
    let start = Instant::now();
    f();
    start.elapsed().as_secs_f64() * 1000.0
}

#[test]
#[ignore = "a measurement, not a check"]
fn measure() {
    let mut s = session();
    println!("first push_history: {:.1} ms", ms(|| s.push_history("first")));
    println!("memory of the first state: {:.1} MB", s.history.memory_used() as f64 / 1e6);
    println!("push_history without a change: {:.1} ms", median(|| ms(|| s.push_history("again"))));
    let mut x = 0;
    let push = median(|| {
        x += 40;
        s.doc.layers[5].pixels.set_pixel(x, 700, Rgba8::black());
        ms(|| s.push_history("dot"))
    });
    println!("push_history after a small change: {push:.1} ms");
    println!("undo: {:.1} ms", median(|| ms(|| assert!(s.undo()))));
    println!("redo: {:.1} ms", median(|| ms(|| assert!(s.redo()))));

    let mut s = session();
    s.push_history("start");
    let start = s.history.memory_used();
    for i in 0..50u32 {
        s.push_history("Brush");
        let (cx, cy) = (100 + i * 30, 200 + (i * 97) % 700);
        for y in cy - 10..cy + 10 {
            for x in cx - 10..cx + 10 {
                s.doc.layers[3].pixels.set_pixel(x, y, Rgba8::new(200, 10, 10, 255));
            }
        }
    }
    s.push_history("end");
    println!("memory of 50 brush dabs (20 px): {:.2} MB", (s.history.memory_used() - start) as f64 / 1e6);
    println!("command dispatch without a change (history.list): {:.1} ms", median(|| ms(|| drop(s.dispatch("history.list", &json!({})).unwrap()))));

    let s = session();
    let mut bytes = Vec::new();
    println!("save: {:.0} ms", median(|| ms(|| bytes = super::project_file::encode(&s, Vec::new()).unwrap())));
    println!("file size: {:.1} MB", bytes.len() as f64 / 1e6);
    let mut t = StudioSession::new_blank("t", 1, 1, Rgba8::white());
    println!("open: {:.0} ms", median(|| ms(|| t.open_bytes("b.rcraft", &bytes, None).unwrap())));
}

/// Writes one file of each format to the directory in `RATTLECRAFT_SAMPLES`, so that other
/// programs can check the files.
#[test]
#[ignore = "writes files for other programs"]
fn write_samples() {
    let dir = std::path::PathBuf::from(std::env::var("RATTLECRAFT_SAMPLES").expect("RATTLECRAFT_SAMPLES must be a directory"));
    let mut s = StudioSession::new_blank("Sample.rcraft", 40, 20, Rgba8::new(255, 0, 0, 0));
    for y in 0..20 {
        for x in 20..40 {
            let color = if y < 10 { Rgba8::new(0, 0, 255, 255) } else { Rgba8::new(255, 255, 255, 128) };
            s.doc.layers[0].pixels.set_pixel(x, y, color);
        }
    }
    s.doc.ppi = 144;
    for format in super::file::FORMATS {
        let path = dir.join(format!("flat.{format}")).display().to_string();
        s.dispatch("file.export.exportAs", &json!({"path": path, "matte": "#204060", "quality": 100})).unwrap();
    }
    let path = dir.join("scaled.png").display().to_string();
    s.dispatch("file.export.exportAs", &json!({"path": path, "scale": 250, "resampling": "nearest"})).unwrap();
    let mut s = super::tests::full_session();
    let path = dir.join("project.rcraft").display().to_string();
    s.dispatch("file.save", &json!({"path": path})).unwrap();
}
