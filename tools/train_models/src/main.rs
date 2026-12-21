//! Trains the neural networks of the RattleCraft engine.
#![forbid(unsafe_code)]

mod autograd;
mod degrade;
mod rng;
mod scene;
mod train;

use std::time::Instant;

use rattlecraft_engine::studio5::neural::conv::{ConvSpec, conv2d};
use rattlecraft_engine::studio5::neural::tensor::{Shape, Tensor};

fn bench() {
    for threads in [1, 2, 4] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| {
            for (c, h, w) in [(32, 48, 48), (32, 64, 64), (32, 256, 256), (32, 270, 1920), (24, 540, 960)] {
                let x = Tensor::filled(Shape::new(1, c, h, w), 0.5).unwrap();
                let spec = ConvSpec::same(c, c, 3);
                let weight = vec![0.01; spec.weight_count()];
                let macs = (spec.weight_count() * h * w) as f64;
                let reps = (3.0e9 / macs).ceil() as usize;
                let mut best = f64::MAX;
                for _ in 0..3 {
                    let t = Instant::now();
                    for _ in 0..reps {
                        std::hint::black_box(conv2d(&x, &weight, None, &spec).unwrap());
                    }
                    best = best.min(t.elapsed().as_secs_f64() / reps as f64);
                }
                println!("{threads} threads, {c} channels, {w}x{h}: {:.2} GMAC/s, {:.2} ms", macs / best / 1e9, best * 1e3);
            }
        });
    }
}

/// Writes a sheet with training images, to look at them.
fn samples(path: &str) {
    let studio = scene::Studio::new();
    let mut sheet = scene::Image::new(1280, 960, [0.0; 3]);
    for i in 0..48 {
        let img = studio.image(&mut rng::Rng::new(i as u64), 160);
        for y in 0..160 {
            let at = (i / 8 * 160 + y) * 1280 + i % 8 * 160;
            sheet.px[at..at + 160].copy_from_slice(&img.px[y * 160..][..160]);
        }
    }
    sheet.save(path.as_ref());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let task = |name: &str| match name {
        "superres" => train::Task::SuperResolution,
        "denoise" => train::Task::Denoise,
        _ => panic!("the task is superres or denoise"),
    };
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["bench"] => bench(),
        ["samples", path] => samples(path),
        ["train", name, minutes, threads, dir] => {
            train::train(task(name), minutes.parse().expect("minutes"), threads.parse().expect("threads"), dir.as_ref());
        }
        ["evaluate", name, dir] => {
            let tests = train::tests(&scene::Studio::new());
            train::evaluate(task(name), &train::load(task(name), dir.as_ref()), &tests, true);
        }
        _ => eprintln!("usage: train-models bench | samples <png> | train <superres|denoise> <minutes> <threads> <folder> | evaluate <superres|denoise> <folder>"),
    }
}
