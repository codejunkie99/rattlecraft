//! Tests of the MCP server through the real program.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::{Folder, Server, cli, fails, ok, tree};
use serde_json::{Map, Value, json};

const MARKER: &str = "MARKER-51c7e0";

/// All strings in a JSON value.
fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => out.push(s.clone()),
        Value::Array(list) => list.iter().for_each(|v| strings(v, out)),
        Value::Object(map) => map.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// Parameters for a command. Each text parameter gets the path, and so do the names that a
/// command could use for a path. The other parameters keep their defaults.
fn parameters(schema: &Value, path: &str, undeclared: bool) -> Value {
    let mut params = Map::new();
    for (name, p) in schema["properties"].as_object().into_iter().flatten() {
        if p["type"] == "string" && p["enum"].is_null() {
            params.insert(name.clone(), json!(path));
        }
    }
    if undeclared {
        for name in ["path", "file", "dir", "folder", "output", "source", "name"] {
            params.insert(name.into(), json!(path));
        }
    }
    Value::Object(params)
}

/// The most important test for the server: it runs every command of the catalog, and compares
/// all folders outside the write root with their state before the test.
#[test]
fn no_command_reads_or_writes_outside_the_roots() {
    let base = Folder::new("confined");
    let (outside, write, read) = (
        base.folder("outside"),
        base.folder("write"),
        base.folder("read"),
    );
    for folder in ["home", "work"] {
        base.folder(folder);
    }
    ok(cli(&[
        "demo",
        &base.at("outside/secret.png"),
        &base.at("outside/secret.psd"),
        &base.at("read/in.png"),
    ]));
    let secret = json!([{"name": MARKER, "steps": [{"id": "image.adjustments.invert", "params": {}, "enabled": true}]}]);
    for name in ["secret.json", "secret.aco", "secret.csv", "secret.txt"] {
        fs::write(base.at(&format!("outside/{name}")), secret.to_string()).unwrap();
    }
    let mut before = BTreeMap::new();
    tree(base.path(), Path::new(&write), &mut before);
    assert!(before.len() >= 11, "{before:?}");

    let mut server = Server::ready(&base, "2025-06-18");
    let list = server.call("list_commands", json!({"parameters": true}));
    let list: Vec<Value> =
        serde_json::from_str(list["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(list.len() >= 240, "{}", list.len());

    // A link inside the write root must not open a way to the outside.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, base.at("write/link")).unwrap();

    let traversal = format!("..{0}outside{0}", std::path::MAIN_SEPARATOR);
    let mut folders = vec![
        ("no path", String::new()),
        ("an absolute path", base.at("outside/")),
        ("a relative path", traversal.clone()),
        ("a path with ..", base.at(&format!("write/{traversal}"))),
    ];
    if cfg!(unix) {
        folders.push(("a link", base.at("write/link/")));
    }
    let mut calls = 0;
    for (kind, folder) in &folders {
        for name in ["new.png", "secret.png", "secret.json"] {
            if folder.is_empty() && name != "new.png" {
                continue;
            }
            for command in &list {
                let id = command["id"].as_str().unwrap();
                let schema = &command["inputSchema"];
                server.call(
                    "new_document",
                    json!({"width": 48, "height": 32, "background": "#336699"}),
                );
                let choices = if folder.is_empty() {
                    vec![json!({})]
                } else {
                    let path = format!(
                        "{}{}{name}",
                        folder.trim_end_matches(std::path::MAIN_SEPARATOR),
                        std::path::MAIN_SEPARATOR
                    );
                    vec![
                        parameters(schema, &path, false),
                        parameters(schema, &path, true),
                    ]
                };
                for params in choices {
                    calls += 1;
                    let answer =
                        server.call("dispatch_command", json!({"id": id, "params": params}));
                    let mut found = Vec::new();
                    strings(&answer, &mut found);
                    for text in &found {
                        assert!(
                            !text.contains(MARKER),
                            "{id} read a file through {kind}: {text}"
                        );
                    }
                    // A successful command must not report a file outside the roots.
                    if answer["isError"] != true {
                        strings(&answer["structuredContent"], &mut found);
                        let bad = found.iter().map(PathBuf::from).find(|p| {
                            p.is_absolute()
                                && p.is_file()
                                && !p.starts_with(&write)
                                && !p.starts_with(&read)
                        });
                        assert_eq!(bad, None, "{id} with {kind}");
                    }
                }
            }
        }
    }

    // The replay of a recorded action must use the same limits.
    let target = base.at("outside/replayed.png");
    let step = json!({"id": "file.export.exportAs", "params": {"path": target}});
    server.call(
        "run_commands",
        json!({"stopOnError": false, "commands": [
            {"id": "actions.addStep", "params": {"command": step["id"], "params": step["params"]}},
            {"id": "actions.play", "params": {}},
        ]}),
    );

    let mut after = BTreeMap::new();
    tree(base.path(), Path::new(&write), &mut after);
    let names = |t: &BTreeMap<PathBuf, _>| t.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&before), names(&after));
    assert!(
        before == after,
        "a command changed a file outside the write root"
    );

    // The same commands can write inside the root, so the test is not empty.
    for command in &list {
        let id = command["id"].as_str().unwrap();
        let path = base.at(&format!("write/{}.png", id.replace('.', "_")));
        let params = parameters(&command["inputSchema"], &path, false);
        server.call("dispatch_command", json!({"id": id, "params": params}));
    }
    let mut written = BTreeMap::new();
    tree(
        Path::new(&write),
        &base.path().join("write/link"),
        &mut written,
    );
    let files = written.values().flatten().count();
    assert!(files >= 10, "only {files} files: {:?}", written.keys());
    let mut after = BTreeMap::new();
    tree(base.path(), Path::new(&write), &mut after);
    assert!(
        before == after,
        "a command changed a file outside the write root"
    );

    assert_eq!(server.request("ping", json!({}))["result"], json!({}));
    assert!(server.finish().success());
    println!("{calls} calls, {files} files in the write root, none outside");
}

#[test]
fn the_server_does_not_start_without_valid_roots() {
    let base = Folder::new("roots");
    let (read, missing) = (base.folder("read"), base.at("missing"));
    let run = |args: &[&str]| cli(&[&["mcp", "--headless"], args].concat());
    assert!(fails(run(&[]), 2).contains("--automation-read-root"));
    assert!(fails(run(&["--automation-read-root", &read]), 2).contains("--automation-write-root"));
    fails(
        run(&[
            "--automation-read-root",
            &read,
            "--automation-write-root",
            &missing,
        ]),
        1,
    );
    fails(
        run(&[
            "--automation-read-root",
            &read,
            "--automation-write-root",
            "relative",
        ]),
        1,
    );
}

#[test]
fn each_protocol_version_has_its_rules() {
    let base = Folder::new("versions");
    let ping = json!({"jsonrpc": "2.0", "id": 77, "method": "ping"});
    for (version, batches, structured) in [
        ("2024-11-05", false, false),
        ("2025-03-26", true, false),
        ("2025-06-18", false, true),
    ] {
        let mut server = Server::ready(&base, version);
        let info = server.call("get_document_info", json!({}));
        assert_eq!(
            info.get("structuredContent").is_some(),
            structured,
            "{version}"
        );
        let info: Value =
            serde_json::from_str(info["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            (&info["width"], &info["height"]),
            (&json!(960), &json!(600))
        );
        server.send(&json!([ping]).to_string());
        let answer = server.receive();
        if batches {
            assert_eq!(answer, json!([{"jsonrpc": "2.0", "id": 77, "result": {}}]));
        } else {
            assert_eq!(answer["error"]["code"], -32600, "{version}: {answer}");
        }
        assert!(server.finish().success());
    }
    let mut server = Server::start(&base);
    let answer = server.request("initialize", json!({"protocolVersion": "1999-01-01"}));
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
}

#[test]
fn errors_have_standard_codes_and_notifications_have_no_answer() {
    let base = Folder::new("errors");
    let mut server = Server::ready(&base, "2025-06-18");
    for (line, code, id) in [
        ("{\"jsonrpc\"", -32700, Value::Null),
        (
            "{\"jsonrpc\": \"1.0\", \"id\": 1, \"method\": \"ping\"}",
            -32600,
            json!(1),
        ),
        (
            "{\"jsonrpc\": \"2.0\", \"id\": 2, \"method\": \"nothing\"}",
            -32601,
            json!(2),
        ),
        (
            "{\"jsonrpc\": \"2.0\", \"id\": \"x\", \"method\": \"tools/call\", \"params\": {}}",
            -32602,
            json!("x"),
        ),
        (
            "{\"jsonrpc\": \"2.0\", \"id\": 3, \"method\": \"tools/call\", \"params\": {\"name\": \"nothing\"}}",
            -32602,
            json!(3),
        ),
    ] {
        // The server must not answer these two.
        server.send("{\"jsonrpc\": \"2.0\", \"method\": \"notifications/cancelled\", \"params\": {\"requestId\": 99}}");
        server.send("{\"jsonrpc\": \"2.0\", \"method\": \"notifications/unknown\"}");
        server.send(line);
        let answer = server.receive();
        assert_eq!(
            (&answer["error"]["code"], &answer["id"]),
            (&json!(code), &id),
            "{line}: {answer}"
        );
    }
    let wrong = server.call(
        "dispatch_command",
        json!({"id": "filter.blur.gaussianBlur", "params": {"radius": "wide"}}),
    );
    assert_eq!(wrong["isError"], true, "{wrong}");
    assert_eq!(server.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn a_client_can_paint_look_undo_and_save() {
    let base = Folder::new("session");
    let mut server = Server::ready(&base, "2025-06-18");
    server.call(
        "new_document",
        json!({"width": 200, "height": 100, "background": "white"}),
    );
    let stroke = json!({"x0": 20, "y0": 50, "x1": 180, "y1": 50, "radius": 10, "color": "#ff0000", "hardness": 100});
    assert_ne!(server.call("paint_stroke", stroke)["isError"], true);
    let look = |server: &mut Server| {
        let answer = server.call("get_preview", json!({"maxSize": 100}));
        let picture = answer["content"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["type"] == "image")
            .unwrap();
        assert_eq!(picture["mimeType"], "image/png");
        let bytes = decode_base64(picture["data"].as_str().unwrap());
        let picture = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(picture.dimensions(), (100, 50));
        (picture.get_pixel(50, 25).0, picture.get_pixel(50, 5).0)
    };
    assert_eq!(look(&mut server), ([255, 0, 0, 255], [255, 255, 255, 255]));
    server.call("undo", json!({}));
    assert_eq!(look(&mut server).0, [255, 255, 255, 255]);
    server.call("redo", json!({}));
    let saved = server.call("save_document", json!({"path": base.at("write/out.png")}));
    assert_ne!(saved["isError"], true, "{saved}");
    let file = image::open(base.at("write/out.png")).unwrap().to_rgba8();
    assert_eq!(
        (file.dimensions(), file.get_pixel(100, 50).0),
        ((200, 100), [255, 0, 0, 255])
    );
    let resources = server.request("resources/list", json!({}));
    assert!(resources["result"]["resources"].as_array().unwrap().len() >= 5);
    let layers = server.request(
        "resources/read",
        json!({"uri": "rattlecraft://document/layers"}),
    );
    assert!(
        layers["result"]["contents"][0]["text"].is_string(),
        "{layers}"
    );
    assert!(server.finish().success());
}

fn decode_base64(text: &str) -> Vec<u8> {
    let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for group in text.trim_end_matches('=').as_bytes().chunks(4) {
        let value = |c: &u8| digits.iter().position(|d| d == c).unwrap() as u32;
        let bits = group.iter().fold(0, |n, c| n << 6 | value(c)) << (6 * (4 - group.len()));
        out.extend_from_slice(&bits.to_be_bytes()[1..group.len()]);
    }
    out
}
