//! RattleCraft Headless CLI & Root-Confined Stdio MCP Server.
//!
//! Usage:
//!   rattlecraft-cli commands
//!   rattlecraft-cli demo <out.{rcraft,psd,png,jpg,webp,bmp,tga,tiff,qoi,ppm}>
//!   rattlecraft-cli info <in>
//!   rattlecraft-cli run <in> [--cmd <id> [--params '<json>']]... --out <out>
//!   rattlecraft-cli batch --actions <actions.json> --in <dir> --out <dir>
//!   rattlecraft-cli mcp --headless --automation-read-root <dir> --automation-write-root <dir>

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use rattlecraft_engine::codecs_io::{open_document_file, save_document_file};
use rattlecraft_engine::mcp::run_mcp_stdio;
use rattlecraft_engine::session::{COMMAND_CATALOG, StudioSession};
use serde_json::{Value, json};

fn print_help() {
    println!(
        "rattlecraft-cli 0.1.0 — Headless RattleCraft Engine & MCP Server\n\n\
         Subcommands:\n\
           commands                                         Print JSON catalog of all commands\n\
           demo <out>                                       Generate showcase composition (rcraft/psd/png/jpg/...)\n\
           info <in>                                        Print document dimensions, layers, and histogram JSON\n\
           run <in> [--cmd <id> [--params '<json>']]... --out <out>\n\
           batch --actions <json> --in <dir> --out <dir>    Apply JSON action list to folder\n\
           mcp --headless --automation-read-root <dir> --automation-write-root <dir>\n"
    );
}

fn run_cli(args: &[String]) -> Result<(), String> {
    match args[0].as_str() {
        "commands" => {
            println!("{}", serde_json::to_string_pretty(COMMAND_CATALOG).unwrap());
            Ok(())
        }
        "demo" => {
            let out = args.get(1).ok_or("Missing <out> path")?;
            let session = StudioSession::new_showcase_doc();
            let n = save_document_file(&session.doc, Path::new(out), 92)?;
            println!("Wrote {} ({} bytes, {} layers)", out, n, session.doc.layers.len());
            Ok(())
        }
        "info" => {
            let inp = args.get(1).ok_or("Missing <in> path")?;
            let doc = open_document_file(Path::new(inp))?;
            let mut s = StudioSession::new_blank(inp, 1, 1, rattlecraft_engine::color::Rgba8::transparent());
            s.doc = doc;
            let h = s.histogram();
            let layers: Vec<Value> = s.doc.layers.iter().enumerate().map(|(i, l)| json!({
                "index": i,
                "id": l.id,
                "name": String::from_utf8_lossy(&l.name),
                "kind": format!("{:?}", l.kind),
                "blend": StudioSession::blend_mode_label(l.blend),
                "opacity": l.opacity,
                "visible": l.flags.visible,
                "has_mask": l.has_mask,
            })).collect();
            println!("{}", serde_json::to_string_pretty(&json!({
                "path": inp,
                "width": s.doc.w,
                "height": s.doc.h,
                "ppi": s.doc.ppi,
                "layers": layers,
                "histogram": {
                    "mean_luma": h.mean_luma,
                    "median_luma": h.median_luma,
                    "min_luma": h.min_luma,
                    "max_luma": h.max_luma,
                    "total_pixels": h.total_pixels
                }
            })).unwrap());
            Ok(())
        }
        "run" => run_pipeline(&args[1..]),
        "batch" => run_batch(&args[1..]),
        "mcp" => run_mcp(&args[1..]),
        other => Err(format!("Unknown subcommand: {other}")),
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_help();
        return;
    }
    if let Err(e) = run_cli(&args) {
        eprintln!("error: {e}");
        process::exit(1);
    }
}

fn run_pipeline(args: &[String]) -> Result<(), String> {
    let inp = args.first().ok_or("Missing <in> path")?;
    let mut session = StudioSession::new_blank(inp, 1, 1, rattlecraft_engine::color::Rgba8::transparent());
    session.doc = open_document_file(Path::new(inp))?;
    let mut out_path: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--cmd" => {
                let id = args.get(i + 1).ok_or("Missing command id after --cmd")?;
                let mut params = json!({});
                if args.get(i + 2).map(|s| s.as_str()) == Some("--params") {
                    let raw = args.get(i + 3).ok_or("Missing JSON after --params")?;
                    params = serde_json::from_str(raw).map_err(|e| format!("Invalid --params JSON: {e}"))?;
                    i += 2;
                }
                session.dispatch(id, &params)?;
                i += 2;
            }
            "--out" => {
                out_path = Some(args.get(i + 1).ok_or("Missing path after --out")?.clone());
                i += 2;
            }
            other => return Err(format!("Unexpected flag in run: {other}")),
        }
    }
    let out = out_path.ok_or("Missing --out <path>")?;
    let n = save_document_file(&session.doc, Path::new(&out), 92)?;
    println!("Saved {} ({} bytes)", out, n);
    Ok(())
}

fn run_batch(args: &[String]) -> Result<(), String> {
    let mut actions_path = None;
    let mut in_dir = None;
    let mut out_dir = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--actions" => { actions_path = args.get(i + 1).cloned(); i += 2; }
            "--in" => { in_dir = args.get(i + 1).cloned(); i += 2; }
            "--out" => { out_dir = args.get(i + 1).cloned(); i += 2; }
            other => return Err(format!("Unexpected flag in batch: {other}")),
        }
    }
    let actions_raw = fs::read_to_string(actions_path.ok_or("Missing --actions")?)
        .map_err(|e| format!("Cannot read actions: {e}"))?;
    let actions: Vec<Value> = serde_json::from_str(&actions_raw).map_err(|e| e.to_string())?;
    let src = PathBuf::from(in_dir.ok_or("Missing --in")?);
    let dst = PathBuf::from(out_dir.ok_or("Missing --out")?);
    fs::create_dir_all(&dst).map_err(|e| e.to_string())?;
    let mut count = 0usize;
    for entry in fs::read_dir(&src).map_err(|e| e.to_string())? {
        let p = entry.map_err(|e| e.to_string())?.path();
        if !p.is_file() {
            continue;
        }
        let Ok(doc) = open_document_file(&p) else { continue; };
        let mut s = StudioSession::new_blank("batch", 1, 1, rattlecraft_engine::color::Rgba8::transparent());
        s.doc = doc;
        for act in &actions {
            if let Some(id) = act.get("id").and_then(|v| v.as_str()) {
                let params = act.get("params").cloned().unwrap_or_else(|| json!({}));
                s.dispatch(id, &params)?;
            }
        }
        let out_name = p.file_name().unwrap();
        save_document_file(&s.doc, &dst.join(out_name), 92)?;
        count += 1;
    }
    println!("Processed {count} file(s).");
    Ok(())
}

fn run_mcp(args: &[String]) -> Result<(), String> {
    let mut read_root: Option<PathBuf> = None;
    let mut write_root: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--headless" => i += 1,
            "--automation-read-root" => { read_root = args.get(i + 1).map(PathBuf::from); i += 2; }
            "--automation-write-root" => { write_root = args.get(i + 1).map(PathBuf::from); i += 2; }
            other => return Err(format!("Unexpected flag in mcp: {other}")),
        }
    }
    let rr = read_root.ok_or("mcp refuses to start without --automation-read-root")?;
    let wr = write_root.ok_or("mcp refuses to start without --automation-write-root")?;
    run_mcp_stdio(rr, wr)
}
