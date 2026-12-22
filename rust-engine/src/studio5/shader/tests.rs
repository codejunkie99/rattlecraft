//! Tests of the complete path: text, compiler, machine, packages and commands.

use rayon::prelude::*;
use serde_json::json;

use super::examples::EXAMPLES;
use super::image::FloatImage;
use super::plugins::{Kind, pack_shader, read};
use super::render::*;
use super::*;
use crate::io_policy::IoPolicy;
use crate::rt_core::color::BlendMode;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::studio_pro4::{run_shader_vm, shader_plugin_presets};
use crate::studio5::blend::BLEND_MODES;
use crate::studio5::compositor::math::blend_color;
use crate::studio5::zip;

const FILM_LOOK: &[u8] = include_bytes!("../../../../examples/plugins/film-look.rcplugin");
const PAPER: &[u8] = include_bytes!("../../../../examples/plugins/paper.rcplugin");
const QUICK_TOOLS: &[u8] = include_bytes!("../../../../examples/plugins/quick-tools.rcplugin");
const SOLARIZE: &[u8] = include_bytes!("../../../../examples/plugins/solarize-python.rcplugin");
const THRESHOLD: &[u8] = include_bytes!("../../../../examples/plugins/threshold-shell.rcplugin");

/// An image with many different colors, and with transparent pixels.
fn sample(w: u32, h: u32) -> Surface {
    let mut s = Surface::blank(w, h);
    for y in 0..h {
        for x in 0..w {
            let n = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(1_597_334_677)).wrapping_mul(3_266_489_917);
            let a = if n >> 28 == 0 {
                0
            } else if n >> 28 < 4 {
                (n >> 8) as u8
            } else {
                255
            };
            s.set_pixel(x, y, Rgba8::new(n as u8, (n >> 8) as u8, (n >> 16) as u8, a));
        }
    }
    s
}

fn run_text(code: &str, src: &Surface) -> Result<Surface, String> {
    let shader = compile(code).ready()?;
    Ok(to_surface(&render(&shader, &from_surface(src), &Inputs::new(&shader))?))
}

/// The four channels of a program for one pixel with the channels `input`.
fn pixel(code: &str, input: [f32; 4], params: &[f32]) -> [f32; 4] {
    let shader = compile(code).ready().unwrap_or_else(|e| panic!("{code}\n{e}"));
    let mut inputs = Inputs::new(&shader);
    params.iter().zip(&mut inputs.params).for_each(|(v, p)| p[0] = *v);
    render(&shader, &FloatImage::from_floats(1, 1, vec![input]), &inputs).unwrap().px[0]
}

fn session(w: u32, h: u32) -> StudioSession {
    let mut s = StudioSession::new_blank("Test", w, h, Rgba8::new(200, 100, 50, 255));
    let at = s.active_layer_idx();
    s.doc.layers[at].pixels = sample(w, h);
    s
}

fn call(s: &mut StudioSession, id: &str, p: Value) -> Result<Value, String> {
    Module.dispatch(s, id, &p)
}

fn pixels(s: &StudioSession) -> Vec<u8> {
    s.doc.layers[s.active_layer_idx()].pixels.data.to_vec()
}

#[test]
fn identity_keeps_all_pixels() {
    let src = sample(131, 17);
    assert_eq!(run_text("color = src(coord);", &src).unwrap().data, src.data);
    assert_eq!(run_text("color.r = color.r;", &src).unwrap().data, src.data);
}

#[test]
fn old_presets_give_the_same_pixels() {
    let src = sample(97, 41);
    for p in shader_plugin_presets() {
        let old = run_shader_vm(&src, p.code).unwrap();
        let new = run_text(p.code, &src).unwrap_or_else(|e| panic!("{}: {e}", p.name));
        let worst = old.data.iter().zip(&new.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "{}: difference {worst}", p.name);
        assert!(compile(p.code).legacy);
    }
}

#[test]
fn old_programs_with_errors_have_diagnostics_and_do_not_crash() {
    for (code, name) in [
        ("r = foo", "unknown-name"),
        ("r = sine(1)", "unknown-function"),
        ("r = (1", "syntax"),
        ("r = 1 +", "syntax"),
        ("r = 1.2.3", "number"),
        ("r = g; b = größe", "unknown-name"),
    ] {
        let c = compile(code);
        assert!(c.shader.is_none() && c.legacy, "{code}");
        assert_eq!(c.diagnostics[0].code, name, "{code}: {:?}", c.diagnostics);
    }
    // Version 4 stopped the program with these texts.
    run_text("r = clamp(r, 1, 0)", &sample(3, 3)).unwrap();
    assert!(compile(&format!("r = {}1", "(".repeat(100_000))).shader.is_none());
}

#[test]
fn functions_agree_with_the_standard_library_in_all_three_paths() {
    let list: &[(&str, fn(f32, f32, f32) -> f32)] = &[
        ("sin(a)", |a, _, _| a.sin()),
        ("cos(a)", |a, _, _| a.cos()),
        ("tan(a * 0.2)", |a, _, _| (a * 0.2).tan()),
        ("asin(a / 8.0)", |a, _, _| (a / 8.0).asin()),
        ("acos(a / 8.0)", |a, _, _| (a / 8.0).acos()),
        ("atan(a)", |a, _, _| a.atan()),
        ("atan(a, b + 0.01)", |a, b, _| a.atan2(b + 0.01)),
        ("sinh(a * 0.5)", |a, _, _| (a * 0.5).sinh()),
        ("cosh(a * 0.5)", |a, _, _| (a * 0.5).cosh()),
        ("tanh(a)", |a, _, _| a.tanh()),
        ("radians(a)", |a, _, _| a.to_radians()),
        ("degrees(a)", |a, _, _| a.to_degrees()),
        ("pow(abs(a) + 0.1, b)", |a, b, _| (a.abs() + 0.1).powf(b)),
        ("exp(a)", |a, _, _| a.exp()),
        ("log(abs(a) + 0.1)", |a, _, _| (a.abs() + 0.1).ln()),
        ("exp2(a)", |a, _, _| a.exp2()),
        ("log2(abs(a) + 0.1)", |a, _, _| (a.abs() + 0.1).log2()),
        ("sqrt(abs(a))", |a, _, _| a.abs().sqrt()),
        ("cbrt(a)", |a, _, _| a.cbrt()),
        ("inversesqrt(abs(a) + 0.5)", |a, _, _| 1.0 / (a.abs() + 0.5).sqrt()),
        ("abs(a)", |a, _, _| a.abs()),
        ("sign(a)", |a, _, _| if a == 0.0 { 0.0 } else { a.signum() }),
        ("floor(a)", |a, _, _| a.floor()),
        ("ceil(a)", |a, _, _| a.ceil()),
        ("round(a)", |a, _, _| a.round()),
        ("trunc(a)", |a, _, _| a.trunc()),
        ("fract(a)", |a, _, _| a - a.floor()),
        ("mod(a, 2.5)", |a, _, _| a - 2.5 * (a / 2.5).floor()),
        ("min(a, b)", |a, b, _| a.min(b)),
        ("max(a, b)", |a, b, _| a.max(b)),
        ("clamp(a, -1.0, 2.0)", |a, _, _| a.clamp(-1.0, 2.0)),
        ("saturate(a)", |a, _, _| a.clamp(0.0, 1.0)),
        ("mix(a, b, c)", |a, b, c| a + (b - a) * c),
        ("step(a, b)", |a, b, _| (b >= a) as u8 as f32),
        ("smoothstep(-2.0, 3.0, a)", |a, _, _| {
            let t = ((a + 2.0) / 5.0).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }),
        ("a + b * c - a", |a, b, c| a + b * c - a),
        ("a / (abs(b) + 0.25)", |a, b, _| a / (b.abs() + 0.25)),
        ("length(vec3(a, b, c))", |a, b, c| (a * a + b * b + c * c).sqrt()),
        ("distance(vec2(a, b), vec2(c, 1.0))", |a, b, c| (a - c).hypot(b - 1.0)),
        ("dot(vec3(a, b, c), vec3(b, c, a))", |a, b, c| a * b + b * c + c * a),
        ("cross(vec3(a, b, c), vec3(1.0, 2.0, 3.0)).y", |a, _, c| c * 1.0 - a * 3.0),
        ("normalize(vec2(a, b + 0.3)).x", |a, b, _| a / a.hypot(b + 0.3)),
        ("reflect(vec2(a, b), vec2(0.0, 1.0)).y", |_, b, _| -b),
        ("rotate(vec2(a, b), c).x", |a, b, c| a * c.cos() - b * c.sin()),
        ("determinant(mat3(a, 0.0, 0.0, 1.0, b, 0.0, 0.0, 2.0, 3.0))", |a, b, _| a * b * 3.0),
        ("luma(vec3(a, b, c))", |a, b, c| 0.2126 * a + 0.7152 * b + 0.0722 * c),
        ("a > b ? c : a", |a, b, c| if a > b { c } else { a }),
        ("float(int(a) * 3 / 2)", |a, _, _| (a as i32 * 3 / 2) as f32),
        ("float(int(a) % 3)", |a, _, _| (a as i32 % 3) as f32),
    ];
    let values = [-7.3f32, -2.2, -1.0, -0.37, 0.0, 0.21, 0.9, 1.0, 3.7, 6.1];
    list.par_iter().for_each(|(code, reference)| {
        for i in 0..values.len() {
            let (a, b, c) = (values[i], values[(i * 3 + 1) % 10], values[(i * 7 + 2) % 10]);
            let varying = pixel(
                &format!("vec4 v = srcNearest(coord); float a = v.r; float b = v.g; float c = v.b; color = vec4({code}, a + b + c, 0.0, 1.0);"),
                [a, b, c, 1.0],
                &[],
            )[0];
            let range = "= 0.0 [-100, 100];";
            let uniform = pixel(
                &format!("param float a {range} param float b {range} param float c {range} color = vec4({code}, a + b + c, 0.0, 1.0);"),
                [0.0; 4],
                &[a, b, c],
            )[0];
            let constant =
                pixel(&format!("float a = {a:?}; float b = {b:?}; float c = {c:?}; color = vec4({code}, a + b + c, 0.0, 1.0);"), [0.0; 4], &[])[0];
            // A program cannot see the sign of a zero, because no operation uses it. The addition
            // removes the sign, and all other bits must be equal.
            let bits = |v: f32| (v + 0.0).to_bits();
            assert_eq!((bits(varying), bits(varying)), (bits(uniform), bits(constant)), "{code} a={a} b={b} c={c}: {varying} {uniform} {constant}");
            let want = reference(a, b, c);
            assert!((varying - want).abs() <= 4.0e-6 * want.abs().max(1.0), "{code} a={a} b={b} c={c}: {varying}, expected {want}");
        }
    });
}

#[test]
fn undefined_operations_have_finite_results() {
    for code in [
        "a / 0.0",
        "0.0 * a / 0.0",
        "sqrt(-a)",
        "log(a - a)",
        "pow(-a, 0.5)",
        "exp(a * 1000.0)",
        "tan(PI * 0.5 * a)",
        "normalize(vec2(a - a)).x",
        "mod(a, 0.0)",
        "a * 1.0e38 * 1.0e38",
        "float(1 / int(a - a))",
        "inversesqrt(a - a)",
        "clamp(a, 1.0, 0.0)",
        "smoothstep(1.0, 1.0, a)",
    ] {
        let v = pixel(&format!("float a = srcNearest(coord).r; color = vec4({code}, 0.0, 0.0, 1.0);"), [1.0; 4], &[])[0];
        assert!(v.is_finite(), "{code}: {v}");
    }
    assert_eq!(pixel("float a = srcNearest(coord).r; color = vec4(a / a, sqrt(a - 1.0), 0.0, 1.0);", [0.0; 4], &[])[..2], [0.0, 0.0]);
}

#[test]
fn color_conversions_return_to_the_start() {
    for i in 0..125 {
        let c = [(i % 5) as f32 / 4.0, (i / 5 % 5) as f32 / 4.0, (i / 25) as f32 / 4.0, 1.0];
        for (to, from) in [("rgbToHsv", "hsvToRgb"), ("rgbToHsl", "hslToRgb"), ("rgbToOklab", "oklabToRgb"), ("srgbToLinear", "linearToSrgb")] {
            let v = pixel(&format!("vec3 c = srcNearest(coord).rgb; color = vec4({from}({to}(c)), 1.0);"), c, &[]);
            assert!(v.iter().zip(&c).all(|(a, b)| (a - b).abs() < 2.0e-3), "{to}: {c:?} gives {v:?}");
        }
    }
    let lab = pixel("color = vec4(rgbToOklab(vec3(1.0, 0.0, 0.0)), 1.0);", [0.0; 4], &[]);
    // The published values for pure red.
    assert!((lab[0] - 0.62796).abs() < 1e-3 && (lab[1] - 0.22486).abs() < 1e-3 && (lab[2] - 0.12585).abs() < 1e-3, "{lab:?}");
}

#[test]
fn blend_modes_agree_with_the_layers() {
    for (mode, name, _) in BLEND_MODES {
        if matches!(mode, BlendMode::PassThrough | BlendMode::Dissolve) {
            continue;
        }
        let shader = compile(&format!("param color b = #000000; param color s = #000000; color = vec4(blend(\"{name}\", b.rgb, s.rgb), 1.0);"));
        let shader = shader.ready().unwrap_or_else(|e| panic!("{name}: {e}"));
        for i in 0..200u32 {
            let n = i.wrapping_mul(2_654_435_761).rotate_left(i % 32);
            let (b, s) =
                (Rgba8::new(n as u8, (n >> 8) as u8, (n >> 16) as u8, 255), Rgba8::new((n >> 24) as u8, (n >> 5) as u8, (n >> 13) as u8, 255));
            let float = |c: Rgba8| [c.r, c.g, c.b, c.a].map(|v| v as f32 / 255.0);
            let mut inputs = Inputs::new(&shader);
            inputs.params = vec![float(b), float(s)];
            let out = render(&shader, &FloatImage::from_floats(1, 1, vec![[0.0; 4]]), &inputs).unwrap().px[0];
            let rgb = |c: Rgba8| [c.r, c.g, c.b].map(|v| v as f32 / 255.0);
            let want = blend_color(*mode, rgb(b), rgb(s), false);
            for (got, want) in out.iter().zip(want) {
                assert!((got - want).abs() <= 1.0e-3, "{name}: {b:?} {s:?} gives {out:?}, expected {want}");
            }
        }
    }
}

#[test]
fn a_convolution_agrees_with_a_direct_sum() {
    let (w, h) = (23usize, 17usize);
    let px: Vec<[f32; 4]> =
        (0..w * h).map(|i| [(i * 37 % 101) as f32 / 100.0, (i * 53 % 97) as f32 / 96.0, (i * 11 % 89) as f32 / 88.0, 1.0]).collect();
    let src = FloatImage::from_floats(w, h, px.clone());
    let code = "kernel g(int x)[4] normalized = exp(-float(x * x) / 6.0); pass a { color = convolveX(g); } pass b { color = convolveY(g); }";
    let shader = compile(code).ready().unwrap();
    let out = render(&shader, &src, &Inputs::new(&shader)).unwrap();
    let weights: Vec<f64> = (-4i32..=4).map(|x| (-(x * x) as f64 / 6.0).exp()).collect();
    let sum: f64 = weights.iter().sum();
    let at = |x: i64, y: i64, c: usize| px[y.clamp(0, h as i64 - 1) as usize * w + x.clamp(0, w as i64 - 1) as usize][c] as f64;
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let mut want = 0.0;
                for (j, wy) in weights.iter().enumerate() {
                    for (i, wx) in weights.iter().enumerate() {
                        want += wx * wy * at(x as i64 + i as i64 - 4, y as i64 + j as i64 - 4, c);
                    }
                }
                let got = out.px[y * w + x][c] as f64;
                assert!((got - want / (sum * sum)).abs() < 1.0e-5, "({x}, {y}) {got}");
            }
        }
    }
}

#[test]
fn type_errors_have_a_position() {
    for code in [
        "float a = vec2(1.0, 2.0);",
        "int i = 1.5;",
        "bool b = 1;",
        "color = vec3(1.0) + vec2(1.0);",
        "color.x = true;",
        "vec2 p = coord.xyz;",
        "color = src(1.0);",
        "float f(float x) { return f(x); } color.r = f(1.0);",
        "color = undefined_name;",
        "param float radius = 200.0 [0, 100];",
        "float a[2]; a[5] = 1.0;",
        "coord = vec2(0.0);",
        "if (1.0) { }",
        "color = tex(missing, coord);",
    ] {
        let c = compile(code);
        assert!(c.shader.is_none(), "{code} has no error");
        let d = c.diagnostics.iter().find(|d| d.is_error()).unwrap();
        assert!(d.line >= 1 && d.column >= 1 && !d.message.is_empty(), "{code}: {d:?}");
        assert!(d.span.end <= code.len(), "{code}: {d:?}");
    }
    let c = compile("float a = b1;\nfloat c = b2;\ncolor.r = b3;");
    assert_eq!(c.diagnostics.iter().filter(|d| d.is_error()).map(|d| d.line).collect::<Vec<_>>(), [1, 2, 3], "one run reports all errors");
}

#[test]
fn budgets_give_an_error() {
    let src = sample(9, 9);
    let e = run_text("float a = coord.x;\nwhile (a > -1.0) { a += 1.0; }\ncolor.r = a;", &src).unwrap_err();
    assert!(e.contains("line 2") && e.contains("steps"), "{e}");
    let e = run_text("param float r = 900.0 [0, 1000]; kernel k(int x)[ceil(r)] normalized = 1.0; color = convolveX(k);", &src).unwrap_err();
    assert!(e.contains("radius"), "{e}");
    let e = run_text("texture paper; color = tex(paper, coord);", &src).unwrap_err();
    assert!(e.contains("paper"), "{e}");
    assert!(compile(&" ".repeat(300_000)).shader.is_none());
}

#[test]
fn all_examples_run_and_do_not_depend_on_the_thread_count() {
    assert!(EXAMPLES.len() >= 24);
    let src = sample(70, 45);
    let pool = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
    let (one, four) = (pool(1), pool(4));
    for e in EXAMPLES {
        let c = compile(e.code);
        assert!(c.diagnostics.is_empty(), "{}: {:?}", e.id, c.diagnostics);
        assert!(!e.description().is_empty() && !c.params.is_empty(), "{}", e.id);
        let a = one.install(|| run_text(e.code, &src)).unwrap_or_else(|m| panic!("{}: {m}", e.id));
        let b = four.install(|| run_text(e.code, &src)).unwrap();
        assert_eq!((a.w, a.h), (70, 45));
        assert!(a.data == b.data, "{} depends on the number of threads", e.id);
        assert!(a.data != src.data, "{} has no effect", e.id);
        for s in [Surface::blank(1, 1), sample(1, 9), sample(65, 1)] {
            run_text(e.code, &s).unwrap_or_else(|m| panic!("{}: {m}", e.id));
        }
    }
}

#[test]
fn the_compiler_survives_random_texts() {
    let words = [
        "float",
        "int",
        "vec2",
        "vec3",
        "vec4",
        "mat3",
        "bool",
        "(",
        ")",
        "{",
        "}",
        "[",
        "]",
        ";",
        ",",
        ".",
        "=",
        "+",
        "-",
        "*",
        "/",
        "%",
        "<",
        ">",
        "==",
        "&&",
        "?",
        ":",
        "if",
        "else",
        "for",
        "while",
        "return",
        "pass",
        "param",
        "kernel",
        "texture",
        "edge",
        "a",
        "b",
        "color",
        "coord",
        "uv",
        "src",
        "sin",
        "mix",
        "1.0",
        "2",
        "0",
        "true",
        "\"x\"",
        "#ff0000",
        "xy",
        "rgb",
        "normalized",
        "é",
        "//",
        "/*",
        "*/",
        "\n",
    ];
    let bases = [
        "param float r = 4.0 [0, 9] px \"R\"; vec3 c = src(coord).rgb * r; color = vec4(c, 1.0);",
        "float f(float a, vec2 b) { return a * b.x; } color.rg = vec2(f(uv.x, uv), 0.5) + uv.yx;",
        "pass a(edge = wrap) { color = src(coord + 1.0); } pass b { color = mix(color, original(coord), 0.5); }",
        "r = clamp(r * 1.28 + 0.06, 0, 1); g = g * luma; b = 1 - b",
        "kernel k = { 0, 1, 0; 1, 2, 1; 0, 1, 0 }; color = convolve(k); if (color.r > 0.5) { color.g = 0.0; }",
        "float w[3]; for (int i = 0; i < 3; i++) { w[i] = float(i); } color.r = w[1];",
    ];
    let src = from_surface(&sample(5, 3));
    let ran: usize = (0..21_000u64)
        .into_par_iter()
        .map(|i| {
            let mut state = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut next = |n: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 20) as usize % n.max(1)
            };
            let text = match i % 3 {
                0 => {
                    let bytes: Vec<u8> = (0..next(120)).map(|_| next(256) as u8).collect();
                    String::from_utf8_lossy(&bytes).into_owned()
                }
                1 => (0..next(60)).map(|_| words[next(words.len())]).collect::<Vec<_>>().join(" "),
                _ => {
                    let mut t: Vec<char> = bases[next(bases.len())].chars().collect();
                    for _ in 0..=next(3) {
                        let at = next(t.len());
                        match next(3) {
                            0 => drop(t.remove(at)),
                            1 => t.splice(at..at, words[next(words.len())].chars()).for_each(drop),
                            _ => t[at] = words[next(words.len())].chars().next().unwrap_or(' '),
                        }
                    }
                    t.into_iter().collect()
                }
            };
            let c = compile(&text);
            for d in &c.diagnostics {
                assert!(d.line >= 1 && d.column >= 1, "{text:?}");
            }
            assert!(c.shader.is_some() || c.diagnostics.iter().any(|d| d.is_error()), "{text:?} has no result and no error");
            // A program with a loop can use its complete budget, which is slow here.
            let Some(shader) = c.shader.filter(|_| !text.contains("for") && !text.contains("while")) else { return 0 };
            if let Ok(out) = render(&shader, &src, &Inputs::new(&shader)) {
                assert!(out.px.iter().flatten().all(|v| v.is_finite()), "{text:?}");
            }
            1
        })
        .sum();
    assert!(ran > 100, "only {ran} programs were correct");
}

#[test]
fn the_command_runs_with_undo_selection_and_locks() {
    let mut s = session(40, 30);
    let before = pixels(&s);
    let v =
        call(&mut s, "filter.shaderPluginRun", json!({"code": "param float a = 1.0 [0, 1]; color.rgb = 1.0 - color.rgb * a;", "params": {"a": 0.5}}))
            .unwrap();
    assert_eq!((v["width"].as_u64(), v["height"].as_u64(), v["parameters"]["a"].as_f64()), (Some(40), Some(30), Some(0.5)), "{v}");
    assert_ne!(pixels(&s), before);
    assert!(s.undo());
    assert_eq!(pixels(&s), before);
    let steps = s.past.len();
    for p in [
        json!({"code": "color = nothing;"}),
        json!({"code": "color.r = 1.0;", "params": {"a": 1}}),
        json!({"code": "color.r = 1.0;", "time": "x"}),
        json!({"code": 5}),
    ] {
        assert!(call(&mut s, "filter.shaderPluginRun", p).is_err());
    }
    assert_eq!((pixels(&s), s.past.len()), (before.clone(), steps), "a command that fails changes nothing");
    let at = s.active_layer_idx();
    s.doc.layers[at].flags.locked_all = true;
    assert!(call(&mut s, "filter.shaderPluginRun", json!({"code": "color.r = 1.0;"})).unwrap_err().contains("locked"));
    assert_eq!(pixels(&s), before);
    let c = call(&mut s, "shader.check", json!({"code": "color = nothing;"})).unwrap();
    assert_eq!((c["ok"].as_bool(), c["errors"].as_u64(), c["diagnostics"][0]["line"].as_u64()), (Some(false), Some(1), Some(1)), "{c}");
}

#[test]
fn presets_can_be_saved_loaded_and_moved_between_sessions() {
    let mut s = session(8, 8);
    let code = "param float a = 1.0 [0, 1]; color.r = a;";
    call(&mut s, "shader.presets.save", json!({"name": "Rot ü", "code": code, "params": {"a": 0.25}})).unwrap();
    assert!(call(&mut s, "shader.presets.save", json!({"name": "rot Ü", "code": code})).is_err());
    assert!(call(&mut s, "shader.presets.save", json!({"name": "Bad", "code": "color = 1;x"})).is_err());
    assert!(call(&mut s, "shader.presets.save", json!({"name": "Vignette", "code": code})).is_err());
    let path = s.io.default_output(&format!("shader-test-{}.json", std::process::id()));
    call(&mut s, "shader.presets.export", json!({"path": path.display().to_string()})).unwrap();
    let mut other = session(8, 8);
    let v = call(&mut other, "shader.presets.import", json!({"path": path.display().to_string()})).unwrap();
    s.io.remove_file(&path).unwrap();
    assert_eq!(v["imported"], json!(1));
    let v = call(&mut other, "shader.presets.load", json!({"name": "Rot ü"})).unwrap();
    assert_eq!((v["code"].as_str(), other.shader_code.as_str()), (Some(code), code));
    let v = call(&mut other, "shader.presets.run", json!({"name": "Rot ü"})).unwrap();
    assert_eq!(v["parameters"]["a"], json!(0.25));
    call(&mut other, "shader.presets.run", json!({"name": "vignette", "params": {"amount": 1}})).unwrap();
    assert!(other.undo());
    assert_eq!(other.v5.shader.presets.len(), 1, "undo does not remove a preset");
    call(&mut other, "shader.presets.delete", json!({"name": "Rot ü"})).unwrap();
    assert!(call(&mut other, "shader.presets.load", json!({"name": "Rot ü"})).is_err());
}

#[test]
fn packages_install_run_and_go_away() {
    let mut s = session(20, 12);
    for data in [FILM_LOOK, PAPER, QUICK_TOOLS, SOLARIZE, THRESHOLD] {
        plugins::install(&mut s, data, false).unwrap();
        assert!(plugins::install(&mut s, data, false).unwrap_err().contains("replace"));
        plugins::install(&mut s, data, true).unwrap();
    }
    let v = call(&mut s, "plugin.list", json!({})).unwrap();
    assert_eq!(v["count"], json!(5), "{v}");
    let before = pixels(&s);
    let v = call(&mut s, "plugin.run", json!({"id": "rattlecraft.film-look", "params": {"grain": 0.2}})).unwrap();
    assert!((v["parameters"]["grain"].as_f64().unwrap() - 0.2).abs() < 1e-6, "{v}");
    assert_ne!(pixels(&s), before);
    assert!(s.undo());
    assert_eq!((pixels(&s), plugins::list(&s).len()), (before, 5));
    call(&mut s, "plugin.disable", json!({"id": "rattlecraft.film-look"})).unwrap();
    assert!(call(&mut s, "plugin.run", json!({"id": "rattlecraft.film-look"})).unwrap_err().contains("disabled"));
    assert!(call(&mut s, "plugin.enable", json!({"id": "rattlecraft.solarize-python"})).unwrap_err().contains("allowProcess"));
    assert!(call(&mut s, "plugin.run", json!({"id": "rattlecraft.quick-tools"})).is_err());
    call(&mut s, "plugin.remove", json!({"id": "rattlecraft.paper"})).unwrap();
    assert!(call(&mut s, "plugin.info", json!({"id": "rattlecraft.paper"})).is_err());
    assert_eq!(plugins::list(&s).len(), 4);
}

#[test]
fn versions_and_bad_packages_are_checked() {
    let code = "color.r = 1.0;";
    let pack = |version: &str| pack_shader("test.one", "One", version, Kind::Filter, code, &Default::default());
    let mut s = session(4, 4);
    plugins::install(&mut s, &pack("1.2.0").unwrap(), false).unwrap();
    assert!(plugins::install(&mut s, &pack("1.1.9").unwrap(), false).is_err());
    let v = plugins::install(&mut s, &pack("1.10.0").unwrap(), false).unwrap();
    assert_eq!(v["replacedVersion"], json!("1.2.0"));
    assert!(pack("1.2").is_err() && pack_shader("Bad Id", "x", "1.0.0", Kind::Filter, code, &Default::default()).is_err());

    let good = json!({"id": "a.b", "name": "A", "version": "1.0.0", "api": 1, "kind": "filter", "runtime": "shader", "entry": "m.rcsl"});
    let make = |key: &str, value: Value, extra: &[(&str, &[u8], bool)]| {
        let mut m = good.clone();
        m[key] = value;
        let text = serde_json::to_vec(&m).unwrap();
        let mut files: Vec<(&str, &[u8], bool)> = vec![("manifest.json", &text, false), ("m.rcsl", code.as_bytes(), false)];
        files.extend_from_slice(extra);
        read(&zip::write(&files).unwrap()).map(|_| ())
    };
    make("name", json!("Größe"), &[]).unwrap();
    for (key, value) in [
        ("api", json!(2)),
        ("api", Value::Null),
        ("id", json!("../x.y")),
        ("id", json!("a")),
        ("version", json!("1.0")),
        ("kind", json!("virus")),
        ("runtime", json!("process")),
        ("entry", json!("missing.rcsl")),
        ("minAppVersion", json!("999.0.0")),
        ("permissions", json!(["everything"])),
        ("name", json!(7)),
    ] {
        assert!(make(key, value.clone(), &[]).is_err(), "{key} = {value}");
    }
    assert!(make("name", json!("A"), &[("../evil", b"x", false)]).is_err());
    assert!(make("name", json!("A"), &[("M.RCSL", b"x", false)]).is_err(), "two names that differ only in capitals");
    let many: Vec<String> = (0..300).map(|i| format!("f{i}")).collect();
    let many: Vec<(&str, &[u8], bool)> = many.iter().map(|n| (n.as_str(), &b"x"[..], false)).collect();
    assert!(make("name", json!("A"), &many).unwrap_err().contains("limit"));
    let large = vec![0u8; 70 << 20];
    assert!(make("name", json!("A"), &[("large", &large, false)]).unwrap_err().contains("unpacked"));

    for n in 0..PAPER.len() {
        assert!(read(&PAPER[..n]).is_err());
        let mut z = PAPER.to_vec();
        z[n] ^= 0x41;
        let _ = read(&z);
    }
}

#[test]
fn a_confined_session_never_starts_a_program() {
    let mut s = session(4, 4);
    let dir = std::env::temp_dir().canonicalize().unwrap();
    plugins::install(&mut s, THRESHOLD, false).unwrap();
    // The plug-in is enabled before the session becomes confined.
    call(&mut s, "plugin.enable", json!({"id": "rattlecraft.threshold-shell", "allowProcess": true})).unwrap();
    s.io = IoPolicy::confined(&dir, &dir).unwrap();
    let before = pixels(&s);
    let e = call(&mut s, "plugin.run", json!({"id": "rattlecraft.threshold-shell"})).unwrap_err();
    assert!(e.contains("cannot start other programs"), "{e}");
    assert_eq!(pixels(&s), before);
    assert!(call(&mut s, "plugin.enable", json!({"id": "rattlecraft.threshold-shell", "allowProcess": true})).is_err());
}

#[cfg(unix)]
mod programs {
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::studio5::shader::plugins::Runtime;
    use crate::studio5::shader::process::{Job, Output, run};

    fn start(script: &str, limit: u64, cancel: Option<&AtomicBool>) -> Result<Output, String> {
        let command = ["sh".to_string(), "{package}/run.sh".into()];
        let files = [("run.sh".to_string(), script.as_bytes().to_vec())];
        let image = sample(3, 2);
        let job = Job {
            id: "test.run",
            command: &command,
            files: &files,
            settings: json!({}),
            image: &image,
            limit: Duration::from_millis(limit),
            cancel,
            progress: None,
        };
        run(&IoPolicy::unrestricted(), &job)
    }

    const HELLO: &str = "IFS= read -r a\nprintf '{\"type\":\"hello\",\"api\":1}\\n'\nIFS= read -r b\n";

    #[test]
    fn a_shell_plug_in_changes_the_layer() {
        let mut s = session(33, 9);
        let want: Vec<u8> = pixels(&s).iter().map(|v| if *v > 127 { 255 } else { 0 }).collect();
        plugins::install(&mut s, THRESHOLD, false).unwrap();
        call(&mut s, "plugin.enable", json!({"id": "rattlecraft.threshold-shell", "allowProcess": true})).unwrap();
        let v = call(&mut s, "plugin.run", json!({"id": "rattlecraft.threshold-shell"})).unwrap();
        assert_eq!((v["width"].as_u64(), pixels(&s)), (Some(33), want));
        assert!(matches!(plugins::list(&s)[0].plugin.runtime, Runtime::Process(_)));
    }

    #[test]
    fn wrong_programs_give_clear_errors() {
        for (script, text) in [
            ("exit 0", "without a result"),
            ("echo problem >&2; exit 3", "problem"),
            ("echo hello", "not JSON"),
            ("printf '{\"type\":\"hello\",\"api\":9}\\n'", "version"),
            ("printf '{\"type\":\"result\",\"width\":3,\"height\":2,\"bytes\":24}\\n'", "not correct at this point"),
            ("printf '{\"type\":\"error\",\"message\":\"no licence\"}\\n'", "no licence"),
        ] {
            let e = start(script, 5000, None).err().unwrap_or_else(|| panic!("{script} has no error"));
            assert!(e.contains(text), "{script}: {e}");
        }
        for (result, text) in [
            ("{\"type\":\"result\",\"width\":3,\"height\":2,\"bytes\":24}\\nabc", "announced"),
            ("{\"type\":\"result\",\"width\":3,\"height\":2,\"bytes\":25}\\n", "needs 24"),
            ("{\"type\":\"result\",\"width\":0,\"height\":2,\"bytes\":0}\\n", "width"),
            ("{\"type\":\"result\",\"width\":3,\"height\":2,\"bytes\":99999999999}\\n", "limit"),
            ("{\"type\":\"result\",\"bytes\":1,\"extension\":\"../x\"}\\na", "extension"),
        ] {
            let e = start(&format!("{HELLO}printf '{result}'"), 5000, None).err().unwrap_or_else(|| panic!("{result} has no error"));
            assert!(e.contains(text), "{result}: {e}");
        }
        assert!(start(&format!("{HELLO}head -c 100000 /dev/zero | tr '\\000' 'x'"), 5000, None).is_err_and(|e| e.contains("too long")));
    }

    #[test]
    fn time_limit_and_cancel_stop_the_program() {
        let from = Instant::now();
        assert!(start("exec sleep 20", 300, None).is_err_and(|e| e.contains("300 ms")));
        assert!(start("exec sleep 20", 20_000, Some(&AtomicBool::new(true))).is_err_and(|e| e.contains("cancelled")));
        assert!(from.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn the_environment_is_clean() {
        let script =
            format!("{HELLO}t=$(env | grep -c -e HOME -e USER -e CARGO || true)\nprintf '{{\"type\":\"error\",\"message\":\"count %s\"}}\\n' \"$t\"");
        assert!(start(&script, 5000, None).is_err_and(|e| e.contains("count 0")));
    }
}

#[test]
fn the_editor_functions_work_on_unfinished_text() {
    use super::editor::{TokenClass, completions, highlight, preview_text};
    let code = "// ä\nparam float radius = 2.0 [0, 9] px;\ncolor = src(coord) * radius; float x = sm";
    let tokens = highlight(code);
    assert!(tokens.windows(2).all(|w| w[0].end <= w[1].start));
    let class = |text: &str| tokens.iter().filter(|t| &code[t.start..t.end] == text).map(|t| t.class).collect::<Vec<_>>();
    assert_eq!(class("// ä"), [TokenClass::Comment]);
    assert_eq!(class("param"), [TokenClass::Keyword]);
    assert_eq!(class("float"), [TokenClass::Type; 2]);
    assert_eq!(class("radius"), [TokenClass::Parameter; 2]);
    assert_eq!(class("src"), [TokenClass::Function]);
    assert_eq!(class("coord"), [TokenClass::Input]);
    assert!(completions(code, code.len()).iter().any(|c| c.text == "smoothstep"));
    assert!(completions("ra", 2).iter().all(|c| c.text.to_lowercase().starts_with("ra")));
    assert!(completions("ä", 1).len() < 200 && completions("color.r", 7).is_empty());
    let s = session(200, 100);
    let before = pixels(&s);
    let p = preview_text(&s, "color.r = 1.0;", &RunRequest::default(), 50).unwrap();
    assert_eq!((p.w, p.h, p.data[0]), (50, 25, 255));
    assert_eq!(pixels(&s), before);
}
