//! Stdio JSON-RPC 2.0 MCP server for RattleCraft.
//! Enforces strict `--automation-read-root` and `--automation-write-root` confinement
//! matching PhotoCraft's security contract.

use std::io::{self, BufRead, Write};
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::rt_core::paint::{BrushMode, BrushParams};
use crate::session::{COMMAND_CATALOG, StudioSession};

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn check_within_root(target: &Path, root: &Path) -> Result<PathBuf, String> {
    let abs_root = std::fs::canonicalize(root).unwrap_or_else(|_| normalize_path(root));
    let abs_target = std::fs::canonicalize(target).unwrap_or_else(|_| {
        if let Some(parent) = target.parent() {
            if let Ok(cp) = std::fs::canonicalize(parent) {
                if let Some(name) = target.file_name() {
                    return cp.join(name);
                }
            }
        }
        normalize_path(target)
    });
    if abs_target.starts_with(&abs_root) {
        Ok(abs_target)
    } else {
        Err(format!("Access denied: {} is outside allowed root {}", target.display(), root.display()))
    }
}

pub fn run_mcp_stdio(read_root: PathBuf, write_root: PathBuf) -> Result<(), String> {
    if !read_root.is_absolute() || !write_root.is_absolute() {
        return Err("--automation-read-root and --automation-write-root must be absolute directories".into());
    }
    let mut session = StudioSession::new_showcase_doc();
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}});
                writeln!(stdout, "{err}").ok();
                stdout.flush().ok();
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "serverInfo": {"name": "rattlecraft", "version": "0.1.0"},
                    "capabilities": {"tools": {}}
                }
            }),
            "notifications/initialized" => continue,
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {"name": "list_commands", "description": "List all RattleCraft command ids, menus, and shortcuts", "inputSchema": {"type": "object", "properties": {}}},
                        {"name": "dispatch_command", "description": "Dispatch any registered RattleCraft command id with JSON params", "inputSchema": {"type": "object", "required": ["id"], "properties": {"id": {"type": "string"}, "params": {"type": "object"}}}},
                        {"name": "get_document_info", "description": "Inspect active document dimensions, layers, selection, and histogram stats", "inputSchema": {"type": "object", "properties": {}}},
                        {"name": "paint_stroke", "description": "Paint a brush stroke segment on the active layer", "inputSchema": {"type": "object", "required": ["x0", "y0", "x1", "y1"], "properties": {"x0": {"type": "integer"}, "y0": {"type": "integer"}, "x1": {"type": "integer"}, "y1": {"type": "integer"}, "radius": {"type": "integer"}, "color": {"type": "array"}}}}
                    ]
                }
            }),
            "tools/call" => {
                let tname = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let result = handle_tool(&mut session, tname, &args, &read_root, &write_root);
                match result {
                    Ok(val) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"content": [{"type": "text", "text": val.to_string()}]}
                    }),
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"isError": true, "content": [{"type": "text", "text": e}]}
                    }),
                }
            }
            _ => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method not found: {method}")}}),
        };
        writeln!(stdout, "{resp}").map_err(|e| e.to_string())?;
        stdout.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn handle_tool(
    session: &mut StudioSession,
    name: &str,
    args: &Value,
    read_root: &Path,
    write_root: &Path,
) -> Result<Value, String> {
    match name {
        "list_commands" => Ok(json!(COMMAND_CATALOG)),
        "get_document_info" => {
            let h = session.histogram();
            let layers: Vec<Value> = session
                .doc
                .layers
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    json!({
                        "index": i,
                        "id": l.id,
                        "name": String::from_utf8_lossy(&l.name),
                        "kind": format!("{:?}", l.kind),
                        "blend": StudioSession::blend_mode_label(l.blend),
                        "opacity": l.opacity,
                        "visible": l.flags.visible,
                        "has_mask": l.has_mask,
                    })
                })
                .collect();
            Ok(json!({
                "title": session.title,
                "width": session.doc.w,
                "height": session.doc.h,
                "ppi": session.doc.ppi,
                "active_layer": session.active_layer_idx(),
                "has_selection": session.doc.has_selection,
                "layers": layers,
                "histogram": {
                    "mean_luma": h.mean_luma,
                    "median_luma": h.median_luma,
                    "min_luma": h.min_luma,
                    "max_luma": h.max_luma,
                    "total_pixels": h.total_pixels
                }
            }))
        }
        "paint_stroke" => {
            let x0 = args.get("x0").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let y0 = args.get("y0").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let x1 = args.get("x1").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let y1 = args.get("y1").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let rad = args.get("radius").and_then(|v| v.as_u64()).unwrap_or(10) as u32;
            session.push_history("Brush Stroke");
            let bp = BrushParams {
                mode: BrushMode::Brush,
                radius: rad,
                hardness: 75,
                opacity: 255,
                flow: 255,
                color: session.foreground,
                spacing_pct: 20,
            };
            session.paint_stroke(x0, y0, x1, y1, bp);
            Ok(json!({"ok": true}))
        }
        "dispatch_command" => {
            let cmd_id = args.get("id").and_then(|v| v.as_str()).ok_or("Missing `id`")?;
            let mut cmd_params = args.get("params").cloned().unwrap_or_else(|| json!({}));
            if cmd_id == "file.open" {
                let p = cmd_params.get("path").and_then(|v| v.as_str()).ok_or("Missing `path`")?;
                let checked = check_within_root(Path::new(p), read_root)?;
                cmd_params["path"] = json!(checked.display().to_string());
            } else if cmd_id.starts_with("file.save") || cmd_id.starts_with("file.export") {
                let p = cmd_params.get("path").and_then(|v| v.as_str()).ok_or("Missing `path`")?;
                let checked = check_within_root(Path::new(p), write_root)?;
                cmd_params["path"] = json!(checked.display().to_string());
            }
            session.dispatch(cmd_id, &cmd_params)
        }
        other => Err(format!("Unknown tool: {other}")),
    }
}
