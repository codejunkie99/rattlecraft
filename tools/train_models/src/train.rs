//! The networks, the training loop and the comparison with classical methods.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rattlecraft_engine::rt_core::raster::Surface;
use rattlecraft_engine::studio5::neural::graph::{Graph, Weight, Weights};
use rattlecraft_engine::studio5::neural::tensor::{Shape, Tensor};
use rayon::prelude::*;
use serde_json::{Value, json};

use crate::autograd::{Adam, Gradients, backward};
use crate::degrade::{self, Filter};
use crate::rng::Rng;
use crate::scene::{Image, Studio, TEST_LEFT, example_image};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Task {
    SuperResolution,
    Denoise,
}

struct Builder {
    r: Rng,
    nodes: Vec<Value>,
    weights: Weights,
}

impl Builder {
    fn conv(&mut self, name: &str, from: Option<&str>, i: usize, o: usize, stride: usize, gain: f32) {
        // The method of He et al. for layers with rectified results.
        let dev = gain * (2.0 / (9 * i) as f32).sqrt();
        let data = (0..o * i * 9).map(|_| self.r.normal().clamp(-2.5, 2.5) * dev).collect();
        self.weights.insert(format!("{name}.weight"), Weight { shape: vec![o, i, 3, 3], data: Arc::new(data) });
        self.weights.insert(format!("{name}.bias"), Weight { shape: vec![o], data: Arc::new(vec![0.0; o]) });
        let mut node = json!({"name": name, "op": "conv2d", "weight": format!("{name}.weight"), "bias": format!("{name}.bias"), "padding": 1, "stride": stride});
        if let Some(from) = from {
            node["inputs"] = json!([from]);
        }
        self.nodes.push(node);
    }

    fn prelu(&mut self, name: &str, channels: usize) {
        self.weights.insert(format!("{name}.slope"), Weight { shape: vec![channels], data: Arc::new(vec![0.2; channels]) });
        self.nodes.push(json!({"name": name, "op": "prelu", "weight": format!("{name}.slope")}));
    }
}

/// The description of the network and its first weights.
pub fn network(task: Task) -> (Value, Weights) {
    let mut b = Builder { r: Rng::new(1), nodes: vec![], weights: Weights::new() };
    let c = 24;
    let (inputs, tail) = match task {
        Task::SuperResolution => {
            b.conv("head", None, 3, c, 1, 1.0);
            (3, 12)
        }
        Task::Denoise => {
            // The network works at half the size, so it is fast and sees a large area.
            b.nodes.push(json!({"name": "small", "op": "pixelUnshuffle", "factor": 2}));
            b.conv("head", None, 16, c, 1, 1.0);
            (4, 12)
        }
    };
    b.prelu("head.act", c);
    let body = if task == Task::SuperResolution { 4 } else { 5 };
    for i in 0..body {
        b.conv(&format!("body{i}"), None, c, c, 1, 1.0);
        b.prelu(&format!("body{i}.act"), c);
    }
    b.nodes.push(json!({"name": "skip", "op": "add", "inputs": [format!("body{}.act", body - 1), "head.act"]}));
    b.conv("tail", None, c, tail, 1, 0.1);
    b.nodes.push(json!({"name": "detail", "op": "pixelShuffle", "factor": 2}));
    if task == Task::SuperResolution {
        b.nodes.push(json!({"name": "smooth", "op": "resize", "mode": "bicubic", "scale": 2, "cubicA": -0.5, "inputs": ["input"]}));
    } else {
        b.nodes.push(json!({"name": "smooth", "op": "sliceChannels", "start": 0, "count": 3, "inputs": ["input"]}));
    }
    b.nodes.push(json!({"name": "result", "op": "add", "inputs": ["smooth", "detail"]}));
    (json!({"inputChannels": inputs, "nodes": b.nodes, "output": "result"}), b.weights)
}

fn tensor(img: &Image, level: Option<f32>) -> Tensor {
    let c = 3 + level.is_some() as usize;
    let mut t = Tensor::filled(Shape::new(1, c, img.h, img.w), level.unwrap_or(0.0) / 255.0).unwrap();
    for y in 0..img.h {
        for k in 0..3 {
            for (v, p) in t.row_mut(0, k, y).iter_mut().zip(&img.px[y * img.w..]) {
                *v = p[k];
            }
        }
    }
    t
}

fn image(t: &Tensor) -> Image {
    let s = t.shape();
    let mut img = Image::new(s.w, s.h, [0.0; 3]);
    for y in 0..s.h {
        for k in 0..3 {
            for (v, p) in t.row(0, k, y).iter().zip(&mut img.px[y * s.w..]) {
                p[k] = *v;
            }
        }
    }
    img.quantize()
}

fn run(graph: &Graph, img: &Image, level: Option<f32>) -> Image {
    let mut values = graph.run_all(tensor(img, level)).unwrap();
    image(&values.swap_remove(graph.output))
}

fn sample(task: Task, pool: &[Image], r: &mut Rng) -> (Tensor, Tensor) {
    let size = 96;
    let img = &pool[r.index(0, pool.len())];
    let (x, y) = (r.index(0, img.w - size + 1), r.index(0, img.h - size + 1));
    let mut patch = img.crop(x, y, size, size);
    let (flip_x, flip_y, turn) = (r.chance(0.5), r.chance(0.5), r.chance(0.5));
    let old = patch.clone();
    let order = if r.chance(0.15) { r.pick(&[[1, 2, 0], [2, 0, 1], [2, 1, 0]]) } else { [0, 1, 2] };
    for (i, p) in patch.px.iter_mut().enumerate() {
        let (mut x, mut y) = (i % size, i / size);
        if turn {
            (x, y) = (y, x);
        }
        let q = old.px[if flip_y { size - 1 - y } else { y } * size + if flip_x { size - 1 - x } else { x }];
        *p = order.map(|c| q[c]);
    }
    match task {
        Task::SuperResolution => {
            let filter = r.pick(&[Filter::Cubic, Filter::Cubic, Filter::Cubic, Filter::Box, Filter::Lanczos]);
            (tensor(&degrade::halve(&patch, filter).quantize(), None), tensor(&patch, None))
        }
        Task::Denoise => {
            let patch = patch.crop(0, 0, 64, 64);
            let sigma = 60.0 * r.unit().powf(1.3);
            (tensor(&degrade::add_noise(&patch, sigma, r), Some(sigma)), tensor(&patch, None))
        }
    }
}

/// The gradients and the loss of one patch. The loss is a smooth absolute difference.
fn patch_gradients(graph: &Graph, x: Tensor, target: &Tensor) -> (Gradients, f64) {
    let values = graph.run_all(x).unwrap();
    let mut seed = values[graph.output].clone();
    let n = seed.data().len() as f32;
    let mut loss = 0.0;
    for (v, t) in seed.data_mut().iter_mut().zip(target.data()) {
        let d = *v - t;
        let l = (d * d + 1e-6).sqrt();
        loss += l as f64;
        *v = d / l / n;
    }
    (backward(graph, &values, seed).unwrap(), loss / n as f64)
}

/// The test images. None of them is in the training pool: the right half of the example image,
/// and new drawings with a seed that the training does not use.
pub fn tests(studio: &Studio) -> Vec<(String, Image)> {
    let full = example_image();
    let mut out = vec![("example-right".to_string(), full.crop(TEST_LEFT, 0, full.w - TEST_LEFT, full.h))];
    let mut r = Rng::new(0xdead_beef_0001);
    out.extend((0..12).map(|i| (format!("drawing{i}"), studio.image_without_example(&mut r, 192))));
    out
}

fn unsharp(img: &Image) -> Image {
    let mut s = Surface::blank(img.w as u32, img.h as u32);
    for (d, p) in s.data.chunks_exact_mut(4).zip(&img.px) {
        d.copy_from_slice(&[(p[0] * 255.0).round() as u8, (p[1] * 255.0).round() as u8, (p[2] * 255.0).round() as u8, 255]);
    }
    let s = rattlecraft_engine::studio_pro4::ai_super_res_2x(&s);
    let px = s.data.chunks_exact(4).map(|p| [0, 1, 2].map(|i| p[i] as f32 / 255.0)).collect();
    Image { w: s.w as usize, h: s.h as usize, px }
}

/// Prints the table with all methods.
pub fn evaluate(task: Task, graph: &Graph, tests: &[(String, Image)], all: bool) -> f64 {
    let mut gain = 0.0;
    let mut count = 0;
    let row = |name: &str, case: &str, results: &[(&str, Image)], truth: &Image| {
        let text: Vec<String> = results
            .iter()
            .map(|(m, i)| format!("{m} {:.2}/{:.4}", degrade::psnr(i, truth, 4), degrade::ssim(i, truth, 4)))
            .collect();
        println!("  {name} {case}: {}", text.join("  "));
    };
    for (name, truth) in tests {
        let cases: &[f32] = if task == Task::Denoise { &[10.0, 25.0, 50.0] } else { &[0.0, 1.0] };
        for &case in cases {
            let (results, label) = match task {
                Task::SuperResolution => {
                    let filter = if case == 0.0 { Filter::Cubic } else { Filter::Box };
                    let small = degrade::halve(truth, filter).quantize();
                    let mut v = vec![("net", run(graph, &small, None)), ("bicubic", degrade::double(&small, Filter::Cubic).quantize())];
                    if all {
                        v.push(("lanczos", degrade::double(&small, Filter::Lanczos).quantize()));
                        v.push(("unsharp", unsharp(&small)));
                    }
                    (v, format!("{filter:?}"))
                }
                Task::Denoise => {
                    let noisy = degrade::add_noise(truth, case, &mut Rng::new(99));
                    let mut v = vec![("net", run(graph, &noisy, Some(case))), ("noisy", noisy.clone())];
                    if all {
                        // The best of three strengths, chosen with the true image: this is an
                        // advantage for the classical method.
                        let best = [0.4, 0.6, 0.8].map(|k| degrade::non_local_means(&noisy, case, case * k).quantize());
                        let best = best.into_iter().max_by(|a, b| degrade::psnr(a, truth, 4).total_cmp(&degrade::psnr(b, truth, 4)));
                        v.push(("nlm", best.unwrap()));
                    }
                    (v, format!("sigma {case}"))
                }
            };
            gain += degrade::psnr(&results[0].1, truth, 4) - degrade::psnr(&results[1].1, truth, 4);
            count += 1;
            if all || name == "example-right" {
                row(name, &label, &results, truth);
            }
        }
    }
    println!("  mean gain over the second method: {:.3} dB", gain / count as f64);
    gain / count as f64
}

/// Writes the description and the weights (32-bit little-endian, in the order of the list).
fn save(dir: &Path, description: &Value, graph: &Graph) {
    let list: Vec<Value> = graph.params.iter().map(|p| json!({"name": p.name, "shape": p.shape})).collect();
    let info = json!({"graph": description, "params": list});
    let bytes: Vec<u8> = graph.params.iter().flat_map(|p| p.data.iter().flat_map(|v| v.to_le_bytes())).collect();
    // The new files replace the old files in one step each, so a stop does not damage them.
    std::fs::write(dir.join("graph.tmp"), serde_json::to_vec_pretty(&info).unwrap()).unwrap();
    std::fs::write(dir.join("weights.tmp"), bytes).unwrap();
    std::fs::rename(dir.join("graph.tmp"), dir.join("graph.json")).unwrap();
    std::fs::rename(dir.join("weights.tmp"), dir.join("weights.bin")).unwrap();
}

pub fn load(task: Task, dir: &Path) -> Graph {
    let (description, first) = network(task);
    let mut graph = Graph::from_json(&description, &first).unwrap();
    let bytes = std::fs::read(dir.join("weights.bin")).unwrap();
    let mut values = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap()));
    for p in &mut graph.params {
        p.data = Arc::new(values.by_ref().take(p.data.len()).collect());
    }
    assert!(values.next().is_none());
    graph
}

/// Trains for `minutes`. `steps` is the expected number of steps: the learning rate falls with
/// the larger of the used parts of the time and of the steps.
pub fn train(task: Task, minutes: f64, threads: usize, dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let start = Instant::now();
    let limit = Duration::from_secs_f64(minutes * 60.0);
    let studio = Studio::new();
    let (description, first) = network(task);
    let mut graph = Graph::from_json(&description, &first).unwrap();
    println!("{task:?}: {} weights, {threads} threads, {minutes} minutes", graph.param_count());
    let mut adam = Adam::new(&graph);
    let threads = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
    threads.install(|| {
        let tests = tests(&studio);
        let make = |i: u64| studio.image(&mut Rng::new(0x1000 + i), 160);
        let mut pool: Vec<Image> = (0..96u64).into_par_iter().map(make).collect();
        println!("first images after {:.1} s", start.elapsed().as_secs_f64());
        let batch = 12;
        let (mut step, mut loss, mut report) = (0u64, 0.0, Instant::now());
        while start.elapsed() < limit {
            let used = start.elapsed().as_secs_f64() / limit.as_secs_f64();
            let warm = (step as f64 / 100.0).min(1.0);
            let rate = 1.5e-3 * warm * (0.02 + 0.98 * 0.5 * (1.0 + (std::f64::consts::PI * used).cos()));
            let results: Vec<(Gradients, f64)> = (0..batch as u64)
                .into_par_iter()
                .map(|i| {
                    let (x, t) = sample(task, &pool, &mut Rng::new(step * 1000 + i));
                    patch_gradients(&graph, x, &t)
                })
                .collect();
            let mut results = results.into_iter();
            let (mut sum, l) = results.next().unwrap();
            loss += l;
            for (g, l) in results {
                loss += l;
                sum.iter_mut().flatten().zip(g.iter().flatten()).for_each(|(a, b)| *a += b);
            }
            sum.iter_mut().flatten().for_each(|v| *v /= batch as f32);
            adam.step(&mut graph, &sum, rate as f32, 0.5);
            step += 1;
            // New images replace the old images during the training.
            if step % 4 == 0 {
                let i = (step / 4) as usize;
                let at = i % pool.len();
                pool[at] = make(96 + i as u64);
            }
            if report.elapsed().as_secs() >= 60 {
                println!("step {step}, {:.1} min, rate {rate:.2e}, loss {:.5}", start.elapsed().as_secs_f64() / 60.0, loss / 60.0f64.max(1.0));
                loss = 0.0;
                let averaged = adam.averaged(&graph);
                evaluate(task, &averaged, &tests, false);
                save(dir, &description, &averaged);
                report = Instant::now();
            }
        }
        let averaged = adam.averaged(&graph);
        save(dir, &description, &averaged);
        println!("finished: {step} steps in {:.1} min", start.elapsed().as_secs_f64() / 60.0);
        evaluate(task, &averaged, &tests, true);
    });
}
