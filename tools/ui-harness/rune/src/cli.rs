//! The command line tool of the harness.

use std::path::{Path, PathBuf};

use crate::app::App;
use crate::raster::Surface;
use crate::runtime::{Env, Runtime};
use crate::style::ColorScheme;

const USAGE: &str = "\
Usage:
  ui-harness list
  ui-harness render <scene|all> --out DIR [--size WxH] [--scale N]
";

pub(crate) fn main<S: 'static>(app: &App<S>, arguments: &[String]) -> i32 {
    match run(app, arguments) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("{message}");
            2
        }
    }
}

fn run<S: 'static>(app: &App<S>, arguments: &[String]) -> Result<(), String> {
    match arguments.first().map(String::as_str) {
        Some("list") => {
            for (name, _) in app.spec.scenes {
                println!("{name}");
            }
            Ok(())
        }
        Some("tree") => {
            let wanted = arguments.get(1).ok_or(USAGE)?;
            for (name, prepare) in app.spec.scenes {
                if wanted == name {
                    let mut runtime = start(app, app.spec.__size, 1.0);
                    prepare(&mut runtime.state);
                    runtime.frame(0.0);
                    for i in 0..runtime.core.tree.items.len() {
                        println!("{}", crate::dump::element(&runtime.core.tree, i));
                    }
                }
            }
            Ok(())
        }
        Some("render") => {
            let wanted = arguments.get(1).ok_or(USAGE)?;
            let mut out = PathBuf::from("out");
            let mut size = app.spec.__size;
            let mut scale = 1.0f32;
            let mut rest = arguments[2..].iter();
            while let Some(name) = rest.next() {
                let value = rest.next().ok_or_else(|| format!("{name} needs a value\n{USAGE}"))?;
                match name.as_str() {
                    "--out" => out = PathBuf::from(value),
                    "--scale" => scale = value.parse().map_err(|_| format!("bad scale {value}"))?,
                    "--size" => {
                        let (w, h) = value.split_once('x').ok_or_else(|| format!("bad size {value}"))?;
                        size = (w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?);
                    }
                    other => return Err(format!("Unknown option {other}\n{USAGE}")),
                }
            }
            for (name, prepare) in app.spec.scenes {
                if wanted != "all" && wanted != name {
                    continue;
                }
                let mut runtime = start(app, size, scale);
                prepare(&mut runtime.state);
                runtime.frame(0.0);
                save(&runtime.draw(true), &out.join(format!("{name}.png")))?;
            }
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    }
}

fn start<S: 'static>(app: &App<S>, size: (f32, f32), scale: f32) -> Runtime<S> {
    let env = Env { system_dark: app.scheme == Some(ColorScheme::Dark), scale };
    Runtime::new((app.spec.__init)(), app.spec.__view, size, env)
}

fn save(surface: &Surface, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    image::save_buffer(path, &surface.data, surface.width as u32, surface.height as u32, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))
}
