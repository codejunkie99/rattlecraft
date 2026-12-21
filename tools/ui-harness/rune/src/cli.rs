//! The command line tool of the harness.

use std::path::{Path, PathBuf};

use crate::app::App;
use crate::raster::Surface;
use crate::runtime::{Env, Runtime};
use crate::style::ColorScheme;
use crate::{dump, report, script};

const USAGE: &str = "\
Usage:
  ui-harness list
  ui-harness render <scene|all> --out DIR [--size WxH] [--scale N]
  ui-harness script <file.jsonl> --out DIR [--scene NAME] [--size WxH] [--scale N]
  ui-harness report <scene|all> [--size WxH] [--json FILE]
  ui-harness tree   <scene|all> [--size WxH]
";

struct Args {
    command: String,
    target: String,
    out: PathBuf,
    scene: Option<String>,
    size: (f32, f32),
    scale: f32,
    json: Option<PathBuf>,
}

fn parse(arguments: &[String], size: (f32, f32)) -> Result<Args, String> {
    let mut args = Args {
        command: arguments.first().cloned().ok_or(USAGE)?,
        target: String::new(),
        out: PathBuf::from("out"),
        scene: None,
        size,
        scale: 1.0,
        json: None,
    };
    let mut rest = arguments[1..].iter();
    while let Some(name) = rest.next() {
        if !name.starts_with("--") {
            args.target = name.clone();
            continue;
        }
        let value = rest.next().ok_or_else(|| format!("{name} needs a value\n{USAGE}"))?;
        match name.as_str() {
            "--out" => args.out = PathBuf::from(value),
            "--scene" => args.scene = Some(value.clone()),
            "--json" => args.json = Some(PathBuf::from(value)),
            "--scale" => {
                let scale = value.parse::<f32>().ok().filter(|s| (0.1..=8.0).contains(s));
                args.scale = scale.ok_or_else(|| format!("bad scale {value}, use a number from 0.1 to 8"))?;
            }
            "--size" => {
                let parts = value.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                args.size = parts
                    .filter(|&(w, h): &(f32, f32)| (1.0..=16384.0).contains(&w) && (1.0..=16384.0).contains(&h))
                    .ok_or_else(|| format!("bad size {value}, use for example 1440x900"))?;
            }
            other => return Err(format!("Unknown option {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

pub(crate) fn main<S: 'static>(app: &App<S>, arguments: &[String]) -> i32 {
    match parse(arguments, app.spec.__size).and_then(|args| run(app, &args)) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("{message}");
            2
        }
    }
}

fn run<S: 'static>(app: &App<S>, args: &Args) -> Result<(), String> {
    match args.command.as_str() {
        "list" => {
            for (name, _) in app.spec.scenes {
                println!("{name}");
            }
            Ok(())
        }
        "render" => {
            for name in scenes(app, &args.target)? {
                save(&start(app, args, Some(name))?.draw(true), &args.out.join(format!("{name}.png")))?;
            }
            Ok(())
        }
        "tree" => {
            for name in scenes(app, &args.target)? {
                let rt = start(app, args, Some(name))?;
                for i in 0..rt.core.tree.items.len() {
                    println!("{}", dump::element(&rt.core.tree, i));
                }
            }
            Ok(())
        }
        "report" => {
            let mut all = Vec::new();
            for name in scenes(app, &args.target)? {
                let rt = start(app, args, Some(name))?;
                all.extend(report::check(name, &rt));
            }
            for finding in &all {
                println!("{finding}");
            }
            println!("{}", report::summary(&all));
            if let Some(path) = &args.json {
                let list: Vec<_> = all.iter().map(report::Finding::json).collect();
                let text = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
                std::fs::write(path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
            }
            Ok(())
        }
        "script" => run_script(app, args),
        _ => Err(USAGE.to_string()),
    }
}

fn run_script<S: 'static>(app: &App<S>, args: &Args) -> Result<(), String> {
    let text = std::fs::read_to_string(&args.target).map_err(|e| format!("Cannot read {}: {e}", args.target))?;
    let mut rt = start(app, args, args.scene.as_deref())?;
    for (number, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let at = |e: String| format!("{}:{}: {e}", args.target, number + 1);
        let step = serde_json::from_str(line).map_err(|e| at(e.to_string()))?;
        if let Some(name) = script::step(&mut rt, app.spec.key_fn(), &step).map_err(at)? {
            save(&rt.draw(true), &args.out.join(format!("{name}.png")))?;
        }
    }
    Ok(())
}

fn scenes<S>(app: &App<S>, wanted: &str) -> Result<Vec<&'static str>, String> {
    let names: Vec<_> = app.spec.scenes.iter().map(|(n, _)| *n).filter(|n| wanted == "all" || wanted == *n).collect();
    if names.is_empty() { Err(format!("Unknown scene `{wanted}`. `ui-harness list` shows all scenes.")) } else { Ok(names) }
}

/// Starts the application, prepares a scene and lays out the first frame.
fn start<S: 'static>(app: &App<S>, args: &Args, scene: Option<&str>) -> Result<Runtime<S>, String> {
    let env = Env { system_dark: app.scheme == Some(ColorScheme::Dark), scale: args.scale };
    let mut rt = Runtime::new((app.spec.__init)(), app.spec.__view, args.size, env);
    if let Some(name) = scene {
        let (_, prepare) = app.spec.scenes.iter().find(|(n, _)| *n == name).ok_or(format!("Unknown scene `{name}`"))?;
        prepare(&mut rt.state);
    }
    rt.frame(0.0);
    Ok(rt)
}

fn save(surface: &Surface, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    image::save_buffer(path, &surface.data, surface.width as u32, surface.height as u32, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    println!("{}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Result<Args, String> {
        parse(&line.split(' ').map(str::to_string).collect::<Vec<_>>(), (800.0, 600.0))
    }

    #[test]
    fn options_can_come_in_any_order_and_have_defaults() {
        let a = args("render --scale 2 all --size 1024x768 --out some/dir").unwrap();
        assert_eq!((a.command.as_str(), a.target.as_str(), a.size, a.scale), ("render", "all", (1024.0, 768.0), 2.0));
        assert_eq!(a.out, Path::new("some/dir"));
        assert_eq!(args("tree x").unwrap().size, (800.0, 600.0));
    }

    #[test]
    fn wrong_options_give_an_error() {
        for line in ["render all --size 10", "render all --scale zero", "render all --scale 0", "render all --what 1", "render --out"] {
            assert!(args(line).is_err(), "{line}");
        }
    }
}
