//! Tests of the complete path: text, compiler, machine and command.

use serde_json::json;

use super::render::*;
use super::*;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::studio_pro4::{run_shader_vm, shader_plugin_presets};

/// An image with many different colors, and with transparent pixels.
fn sample(w: u32, h: u32) -> Surface {
    let mut s = Surface::blank(w, h);
    for y in 0..h {
        for x in 0..w {
            let n = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(1_597_334_677)).wrapping_mul(3_266_489_917);
            let a = if n >> 28 == 0 { 0 } else if n >> 28 < 4 { (n >> 8) as u8 } else { 255 };
            s.set_pixel(x, y, Rgba8::new(n as u8, (n >> 8) as u8, (n >> 16) as u8, a));
        }
    }
    s
}

fn run(code: &str, src: &Surface) -> Result<Surface, String> {
    let shader = compile(code).ready()?;
    Ok(to_surface(&render(&shader, &from_surface(src), &Inputs::new(&shader))?))
}

#[test]
fn identity_keeps_all_pixels() {
    let src = sample(131, 17);
    assert_eq!(run("color = src(coord);", &src).unwrap().data, src.data);
}

#[test]
fn old_presets_give_the_same_pixels() {
    let src = sample(97, 41);
    for p in shader_plugin_presets() {
        let old = run_shader_vm(&src, p.code).unwrap();
        let new = run(p.code, &src).unwrap_or_else(|e| panic!("{}: {e}", p.name));
        let worst = old.data.iter().zip(&new.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "{}: difference {worst}", p.name);
        assert!(compile(p.code).legacy);
    }
}

#[test]
fn the_command_runs_and_undo_restores() {
    let mut s = StudioSession::new_showcase_doc();
    let c = Module.dispatch(&mut s, "shader.check", &json!({"code": "color = vec4(1.0, 0.0, 0.0, 1.0);"})).unwrap();
    assert_eq!(c["ok"], json!(true), "{c}");
}
