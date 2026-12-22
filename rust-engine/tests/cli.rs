//! Tests of the command-line program.

mod common;

use std::fs;
use std::path::Path;

use common::{Folder, cli, cli_with_input, fails, ok};
use image::{Rgba, RgbaImage};
use serde_json::{Value, json};

const INVERT: &str = "image.adjustments.invert";

/// A picture with a different color in each pixel.
fn picture(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 5) as u8, (y * 7) as u8, (x * y) as u8, 255]))
}

fn inverted(source: &RgbaImage) -> RgbaImage {
    let mut out = source.clone();
    for pixel in out.pixels_mut() {
        for c in &mut pixel.0[..3] {
            *c = 255 - *c;
        }
    }
    out
}

fn load(path: impl AsRef<Path>) -> RgbaImage {
    image::open(path).unwrap().to_rgba8()
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// A folder with the picture `in.png`.
fn start(name: &str) -> (Folder, String, RgbaImage) {
    let base = Folder::new(name);
    let source = picture(40, 30);
    let path = base.at("in.png");
    source.save(&path).unwrap();
    (base, path, source)
}

/// Runs the program with fixed arguments and more arguments.
fn with(first: &[&str], more: &[&str]) -> std::process::Output {
    cli(&[first, more].concat())
}

#[test]
fn each_subcommand_has_a_help_text() {
    let general = ok(cli(&["--help"]));
    assert_eq!(ok(with(&[], &[])), general);
    let names: Vec<&str> = general
        .lines()
        .skip_while(|l| *l != "Subcommands:")
        .skip(1)
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    for name in ["info", "open", "convert", "run", "batch", "script", "commands", "render", "mcp", "control", "demo"] {
        assert!(names.contains(&name), "{name}");
    }
    for name in names {
        let text = ok(cli(&[name, "--help"]));
        assert!(text.contains(&format!("Usage: rattlecraft-cli {name}")), "{text}");
        assert_eq!(ok(cli(&["help", name])), text);
    }
    assert!(ok(cli(&["--version"])).starts_with("rattlecraft-cli "));
}

#[test]
fn the_old_syntax_works() {
    let (base, input, source) = start("old");
    let commands = json_of(&ok(cli(&["commands"])));
    assert!(commands.as_array().unwrap().len() >= 240);
    for key in ["id", "label", "menu", "shortcut", "description"] {
        assert!(commands[0].get(key).is_some(), "{key}");
    }
    let demo = base.at("demo.png");
    let text = ok(cli(&["demo", &demo]));
    assert!(text.starts_with(&format!("Wrote {demo} (")), "{text}");
    assert_eq!(load(&demo).dimensions(), (960, 600));

    let info = json_of(&ok(cli(&["info", &input])));
    assert_eq!(info["path"], json!(input));
    assert_eq!((&info["width"], &info["height"]), (&json!(40), &json!(30)));
    assert_eq!(info["histogram"]["total_pixels"], 1200);
    assert_eq!(info["layers"].as_array().unwrap().len(), 1);

    let out = base.at("out.png");
    let flip = "image.imageRotation.flipHorizontal";
    let text = ok(cli(&["run", &input, "--cmd", INVERT, "--params", "{}", "--cmd", flip, "--out", &out]));
    let size = fs::metadata(&out).unwrap().len();
    assert_eq!(text, format!("Saved {out} ({size} bytes)\n"));
    assert_eq!(load(&out), image::imageops::flip_horizontal(&inverted(&source)));

    let actions = json!([{"id": INVERT, "params": {}}]).to_string();
    fs::write(base.at("actions.json"), actions).unwrap();
    base.folder("many");
    fs::copy(&input, base.at("many/a.png")).unwrap();
    fs::write(base.at("many/notes.txt"), "not an image").unwrap();
    let text = ok(cli(&["batch", "--actions", &base.at("actions.json"), "--in", &base.at("many"), "--out", &base.at("done")]));
    assert_eq!(text, "Processed 1 file(s).\n");
    assert_eq!(load(base.at("done/a.png")), inverted(&source));
}

#[test]
fn convert_writes_each_format_and_open_reads_it() {
    let (base, input, source) = start("formats");
    let formats = json_of(&ok(cli(&["formats", "--json"])));
    let mut checked = 0;
    for format in formats.as_array().unwrap() {
        for ext in format["extensions"].as_array().unwrap() {
            let ext = ext.as_str().unwrap();
            let out = base.at(&format!("out.{ext}"));
            if format["write"] != true {
                fails(cli(&["convert", &input, &out]), 2);
                continue;
            }
            ok(cli(&["convert", &input, &out]));
            assert!(fs::metadata(&out).unwrap().len() > 0, "{ext}");
            if format["read"] == true {
                let info = json_of(&ok(cli(&["open", &out])));
                checked += 1;
                // The size of a page depends on the resolution, and an icon has square sizes.
                if !["pdf", "eps", "svg", "ico"].contains(&ext) {
                    assert_eq!((&info["width"], &info["height"]), (&json!(40), &json!(30)), "{ext}");
                }
            }
            // These formats keep all pixel values.
            if ["png", "bmp", "tiff", "qoi", "tga"].contains(&ext) {
                assert_eq!(load(&out).as_raw(), source.as_raw(), "{ext}");
            }
        }
    }
    assert!(checked >= 8, "{checked}");

    let (a, b, c) = (base.at("a.png"), base.at("b.bmp"), base.at("c.psd"));
    // A file with layers keeps its size. The program reports this before it writes the first file.
    let error = fails(cli(&["convert", &input, &a, "--out", &c, "--scale=50"]), 2);
    assert!(error.contains("not with .psd") && !Path::new(&a).exists(), "{error}");
    let text = ok(cli(&["convert", &input, &a, "--out", &b, "--scale=50"]));
    assert_eq!(text.lines().count(), 2);
    assert_eq!((load(&a).dimensions(), load(&b).dimensions()), ((20, 15), (20, 15)));
    ok(cli(&["convert", &input, &c, "--scale=100"]));
}

#[test]
fn run_and_script_give_the_same_result() {
    let (base, input, source) = start("run");
    fs::write(base.at("p.json"), "{\"radius\": 2}").unwrap();
    let blur = "filter.blur.gaussianBlur";
    let (a, b, c) = (base.at("a.png"), base.at("b.png"), base.at("c.png"));
    let params = format!("@{}", base.at("p.json"));
    ok(cli(&["run", &input, blur, "--params", &params, INVERT, "-o", &a]));

    let script = format!("# two steps\n\n{}\n{}\n", json!({"command": blur, "params": {"radius": 2}}), json!({"id": INVERT}));
    fs::write(base.at("s.jsonl"), &script).unwrap();
    ok(cli(&["script", &base.at("s.jsonl"), "--in", &input, "--out", &b]));
    ok(cli_with_input(&["script", "-", "--in", &input, "--out", &c], &script));
    assert_eq!(load(&a), load(&b));
    assert_eq!(load(&a), load(&c));
    assert_ne!(load(&a), inverted(&source));

    // A chain can start without a file and can use the tools of the server.
    let new = json!({"width": 20, "height": 10, "background": "#102030"}).to_string();
    let result = json_of(&ok(cli(&["run", "new_document", "--params", &new, INVERT, "--json", "--out", &a])));
    assert_eq!(result["results"][1]["command"], INVERT);
    assert_eq!(result["files"][0]["bytes"], fs::metadata(&a).unwrap().len());
    assert_eq!(load(&a), RgbaImage::from_pixel(20, 10, Rgba([0xef, 0xdf, 0xcf, 255])));
}

#[test]
fn batch_selects_and_names_files() {
    let (base, input, source) = start("batch");
    base.folder("in/deep");
    for name in ["in/a.png", "in/b.PNG", "in/deep/c.png"] {
        fs::copy(&input, base.at(name)).unwrap();
    }
    source.save(base.at("in/d.bmp")).unwrap();
    let (from, to) = (base.at("in"), base.at("out"));
    let first = ["batch", "--in", &from, "--out", &to];
    let text = ok(with(&first, &["--pattern", "*.png", "--recursive", "--format", "bmp", "--name", "{index}-{stem}.{ext}", INVERT]));
    assert_eq!(text, "Processed 3 file(s).\n");
    for name in ["out/1-a.bmp", "out/2-b.bmp", "out/deep/3-c.bmp"] {
        assert_eq!(load(base.at(name)), inverted(&source), "{name}");
    }
    assert!(!Path::new(&base.at("out/4-d.bmp")).exists());

    // Two files with the same output, and an output that is the input, are errors.
    let err = fails(with(&first, &["--pattern", "*.png", "--name", "same.png"]), 1);
    assert!(err.contains("output of another file"), "{err}");
    let err = fails(cli(&["batch", "--in", &from, "--out", &from, INVERT]), 1);
    assert!(err.contains("--overwrite"), "{err}");
    assert_eq!(load(base.at("in/a.png")), source);
    fs::write(base.at("in/broken.png"), "x").unwrap();
    fails(with(&first, &["--pattern", "broken.png"]), 1);
}

#[test]
fn render_writes_a_small_picture() {
    let (base, input, source) = start("render");
    let out = base.at("small.png");
    let first = ["render", &input, "--out", &out];
    ok(with(&first, &["--max-size", "20"]));
    assert_eq!(load(&out).dimensions(), (20, 15));
    ok(with(&first, &["--region", "5,6,8,4"]));
    assert_eq!(load(&out), image::imageops::crop_imm(&source, 5, 6, 8, 4).to_image());
    fails(cli(&["render", &input, "--out", &base.at("small.jpg")]), 2);
    fails(with(&first, &["--background", "pink"]), 2);
    fails(with(&first, &["--region", "50,0,1,1"]), 1);
}

#[test]
fn exit_codes_tell_the_kind_of_the_error() {
    let (base, input, _) = start("codes");
    let out = base.at("x.png");
    assert!(fails(cli(&["nothing"]), 2).contains("nothing"));
    fails(cli(&["info"]), 2);
    fails(cli(&["info", &input, "--color"]), 2);
    fails(cli(&["info", &base.at("missing.png")]), 3);
    fails(cli(&["convert", &input, &base.at("x.nothing")]), 2);
    // The parent of this output is a file.
    fails(cli(&["convert", &input, &base.at("in.png/x.png")]), 4);
    fails(cli(&["run", &input, INVERT, "--params", "{", "--out", &out]), 2);
    let err = fails(cli(&["run", &input, "--cmd", "filter.gaussianBlur", "--out", &out]), 2);
    assert!(err.contains("filter.blur.gaussianBlur"), "{err}");
    // The program checks the complete chain before it starts.
    let err = fails(cli(&["run", &input, INVERT, "filter.blur.gaussianBlur", "--params", "{\"radius\": \"x\"}", "--out", &out]), 2);
    assert!(err.contains("radius"), "{err}");
    fails(cli(&["run", &input, "select_layer", "--params", "{\"id\": 999}", "--out", &out]), 1);
    assert!(!Path::new(&out).exists());
}

#[test]
fn the_roots_limit_all_files() {
    let (base, input, _) = start("limits");
    let (read, write) = (base.folder("read"), base.folder("write"));
    fs::copy(&input, base.at("read/in.png")).unwrap();
    let roots = ["--read-root", &read, "--write-root", &write];
    let run = |args: &[&str]| with(args, &roots);
    let (inside, outside) = (base.at("read/in.png"), base.at("outside.png"));
    ok(run(&["convert", &inside, &base.at("write/a.png")]));
    fails(run(&["convert", &inside, &outside]), 4);
    fails(run(&["convert", &input, &base.at("write/b.png")]), 3);
    fails(run(&["render", &inside, "--out", &outside]), 4);
    fails(run(&["demo", &outside]), 4);
    fails(run(&["batch", "--in", &read, "--out", &base.at("other")]), 4);
    fs::write(base.at("p.json"), "{}").unwrap();
    let params = format!("@{}", base.at("p.json"));
    fails(run(&["run", &inside, INVERT, "--params", &params]), 3);
    let export = json!({"path": outside}).to_string();
    fails(run(&["run", &inside, "file.export.exportAs", "--params", &export]), 1);
    assert!(!Path::new(&outside).exists() && !Path::new(&base.at("other")).exists());
    // One root alone is an error.
    fails(cli(&["info", &inside, "--read-root", &read]), 2);
}

#[test]
fn control_answers_each_line() {
    let (base, input, source) = start("control");
    let out = base.at("out.png");
    let requests = [
        json!({"id": 1, "command": INVERT}).to_string(),
        "not json".to_string(),
        json!({"id": 2, "command": "save_document", "params": {"path": out}}).to_string(),
        json!({"id": 3, "command": "get_preview", "params": {"maxSize": 16}}).to_string(),
    ];
    let root = base.path().display().to_string();
    let roots = ["--read-root", &root, "--write-root", &root];
    let words = [&["control", &input][..], &roots[..]].concat();
    let text = ok(cli_with_input(&words, &requests.join("\n")));
    let lines: Vec<Value> = text.lines().map(json_of).collect();
    assert_eq!(lines[0]["event"], "ready");
    assert_eq!(lines[0]["document"]["width"], 40);
    let answers: Vec<&Value> = lines.iter().filter(|l| l.get("ok").is_some()).collect();
    let state: Vec<(Value, Value)> = answers.iter().map(|a| (a["id"].clone(), a["ok"].clone())).collect();
    let wanted = [(json!(1), true), (Value::Null, false), (json!(2), true), (json!(3), true)];
    assert_eq!(state, wanted.map(|(id, ok)| (id, json!(ok))));
    assert!(lines.iter().any(|l| l["event"] == "changed" && l["id"] == 1));
    assert!(answers[3]["png"].as_str().unwrap().starts_with("iVBORw0KGgo"));
    assert_eq!(load(&out), inverted(&source));
}

#[test]
fn control_has_the_file_limits_of_the_server() {
    let (base, input, _) = start("control-roots");
    let none: &[&str] = &[];
    for roots in [none, &["--read-root", "."], &["--write-root", "."]] {
        fails(with(&["control"], roots), 2);
    }
    let (read, write) = (base.folder("read"), base.folder("write"));
    let roots = ["--automation-read-root", &read, "--automation-write-root", &write];
    let line = |id: i32, command: &str, path: &str| json!({"id": id, "command": command, "params": {"path": path}}).to_string();
    let (outside, inside) = (base.at("outside.png"), base.at("write/inside.png"));
    let requests = [line(1, "open_document", &input), line(2, "save_document", &outside), line(3, "save_document", &inside)];
    let text = ok(cli_with_input(&[&["control"][..], &roots[..]].concat(), &requests.join("\n")));
    let answers: Vec<bool> = text.lines().map(json_of).filter_map(|l| l["ok"].as_bool()).collect();
    assert_eq!(answers, [false, false, true]);
    assert!(!Path::new(&outside).exists());
    // Without an input file, the document has the default size.
    assert_eq!(load(&inside).dimensions(), (1280, 720));
}

#[test]
fn commands_without_an_input_picture_work() {
    let base = Folder::new("no-input");
    // A new document.
    let out = base.at("new.png");
    let size = r#"{"width": 64, "height": 48}"#;
    ok(cli(&["run", "new_document", "--params", size, "--out", &out]));
    assert_eq!(load(&out).dimensions(), (64, 48));
    // A droplet: make it, and use it on a file.
    let input = base.at("in.png");
    let source = picture(20, 10);
    source.save(&input).unwrap();
    let droplet = base.at("invert.droplet.json");
    let make = json!({"path": droplet, "steps": [{"id": INVERT}]}).to_string();
    ok(cli(&["run", "file.automate.createDroplet", "--params", &make]));
    assert!(Path::new(&droplet).exists());
    let folder = base.folder("droplet");
    let run = json!({"path": droplet, "files": [input], "output": folder}).to_string();
    ok(cli(&["run", "file.automate.runDroplet", "--params", &run]));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    // Actions and a plug-in package.
    ok(cli(&["run", "actions.list", "--json"]));
    let package = concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/plugins/paper.rcplugin");
    let install = json!({"path": package}).to_string();
    let words = ["run", "plugin.install", "--params", &install, "plugin.list", "--json"];
    assert!(ok(cli(&words)).contains("\"count\""));
    // The list of commands with their parameters.
    let list = json_of(&ok(cli(&["commands", "--json"])));
    assert!(list.to_string().contains("\"inputSchema\""));
}

/// Runs the server with a shell script in the place of the window, and calls one tool with the arguments.
#[cfg(unix)]
fn call_with_window(base: &Folder, script: &str, tool: &str, arguments: Value) -> String {
    use std::os::unix::fs::PermissionsExt;

    let program = base.at("window.sh");
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let root = base.path().display().to_string();
    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}});
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
    let words = ["mcp", "--read-root", &root, "--write-root", &root, "--window-timeout", "1", "--window", &program];
    ok(cli_with_input(&words, &format!("{hello}\n{call}\n")))
}

/// The window has changes: it writes its copies in four seconds and then stays open.
#[cfg(unix)]
#[test]
fn the_server_waits_for_the_automatic_copies_of_the_window() {
    let base = Folder::new("window_copies");
    let script = r#"#!/bin/sh
echo '{"event":"ready","document":{}}'
while read -r line; do echo '{"id":1,"ok":true,"result":{}}'; done
sleep 4
echo copy > "$3/copy.txt"
echo '{"event":"end","copies_failed":0}'
exec sleep 60
"#;
    let start = std::time::Instant::now();
    call_with_window(&base, script, "window_state", json!({}));
    assert!(base.path().join("copy.txt").exists());
    assert!(start.elapsed().as_secs() < 25);
}

/// The window reads no request, and the request is longer than the pipe. The time limit must still work.
#[cfg(unix)]
#[test]
fn a_full_pipe_to_the_window_does_not_stop_the_time_limit() {
    let base = Folder::new("window_pipe");
    let script = "#!/bin/sh\necho '{\"event\":\"ready\",\"document\":{}}'\nexec sleep 5\n";
    let points: Vec<[u32; 2]> = (0..10_000).map(|i| [1000 + i, 1000 + i]).collect();
    let text = call_with_window(&base, script, "paint_stroke", json!({"points": points}));
    assert!(text.contains("no answer in 1 seconds"), "{text}");
}

/// A shell script takes the place of the window. It answers some requests, and it ends at `undo`.
#[cfg(unix)]
#[test]
fn the_server_sends_the_tool_calls_to_a_window() {
    use std::os::unix::fs::PermissionsExt;

    let base = Folder::new("window");
    let program = base.at("window.sh");
    let script = r#"#!/bin/sh
[ "$1 $2 $4" = "--control --read-root --write-root" ] || exit 9
echo 'A text that is not JSON'
echo '{"event":"ready","document":{}}'
while read -r line; do
  id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
  case "$line" in
    *window_list_tabs*) echo "{\"event\":\"changed\",\"id\":$id}"
      echo "{\"id\":$id,\"ok\":true,\"result\":{\"tabs\":[\"open\"]}}" ;;
    *get_preview*) sleep 1.4 ;;
    *undo*) exit 3 ;;
    *) echo "{\"id\":$id,\"ok\":false,\"error\":{\"code\":\"failed\",\"message\":\"The window says no\"}}" ;;
  esac
done
"#;
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let root = base.path().display().to_string();
    let call = |id: i32, name: &str| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name}}).to_string();
    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}});
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let requests = [
        hello.to_string(),
        list.to_string(),
        call(2, "window_list_tabs"),
        call(3, "get_layer_tree"),
        call(4, "get_preview"),
        call(5, "undo"),
        call(6, "get_layer_tree"),
    ];
    let words = |program: &str| {
        let words = ["mcp", "--read-root", &root, "--write-root", &root, "--window-timeout", "1", "--window", program];
        cli_with_input(&words, &requests.join("\n"))
    };
    let text = ok(words(&program));
    let answers: Vec<Value> = text.lines().map(json_of).collect();
    assert_eq!(answers.len(), 7, "{text}");
    assert!(answers[1].to_string().contains("window_select_tool"));
    let result = |i: usize| &answers[i]["result"];
    assert_eq!(result(2)["structuredContent"]["tabs"], json!(["open"]));
    for (i, message) in [(3, "The window says no"), (4, "no answer in 1 seconds"), (5, "The window is closed"), (6, "The window is closed")] {
        assert_eq!(result(i)["isError"], true, "{text}");
        assert!(result(i).to_string().contains(message), "{text}");
    }
    fails(words(&base.at("missing")), 1);
}
