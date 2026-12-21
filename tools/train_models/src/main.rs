//! Trains the neural networks of the RattleCraft engine.
#![forbid(unsafe_code)]

mod autograd;
mod rng;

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

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("bench") => bench(),
        _ => eprintln!("usage: train-models bench"),
    }
}
