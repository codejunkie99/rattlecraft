//! The subcommands.

use std::io::{IsTerminal, Read};
use std::path::Path;
use std::time::Duration;

use rattlecraft_engine::io_policy::IoPolicy;
use rattlecraft_engine::mcp::preview::{self, Background, Region};
use rattlecraft_engine::mcp::{self, ServerOptions, catalog, document, formats};
use rattlecraft_engine::rt_core::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use serde_json::{Value, json};

use super::args::{
    Args, CliResult, FAILED, INPUT, Known, OUTPUT, ROOTS, SERVER, error, print, usage,
};
use super::window::Window;
use super::{batch, chain, control, help};

const SAVE: Known = &[("out", true), ("quality", true), ("scale", true)];
const CHAIN: Known = &[("cmd", true), ("params", true), ("json", false)];

pub fn run(arguments: &[String]) -> CliResult {
    let Some((name, rest)) = arguments.split_first() else {
        return print(&help::general());
    };
    match name.as_str() {
        "--help" | "-h" => return print(&help::general()),
        "help" => {
            return match rest {
                [] => print(&help::general()),
                [topic, ..] => print(&help::topic(topic).ok_or_else(|| unknown(topic))?),
            };
        }
        "--version" | "-V" => return print(concat!("rattlecraft-cli ", env!("CARGO_PKG_VERSION"))),
        _ => {}
    }
    let text = help::topic(name).ok_or_else(|| unknown(name))?;
    let mut options = rest.iter().take_while(|a| *a != "--");
    if options.any(|a| a == "--help" || a == "-h") {
        return print(&text);
    }
    let (known, action): (&[Known], fn(&Args) -> CliResult) = match name.as_str() {
        "info" => (&[&[("tree", false)], ROOTS], info),
        "open" => (&[SAVE, ROOTS], |args| convert(args, false)),
        "convert" => (&[SAVE, ROOTS], |args| convert(args, true)),
        "run" => (&[SAVE, CHAIN, ROOTS], run_chain),
        "script" => (&[SAVE, &[("in", true), ("json", false)], ROOTS], script),
        "batch" => (
            &[
                SAVE,
                &[
                    ("cmd", true),
                    ("params", true),
                    ("actions", true),
                    ("script", true),
                    ("in", true),
                    ("pattern", true),
                    ("recursive", false),
                    ("format", true),
                    ("name", true),
                    ("overwrite", false),
                    ("stop-on-error", false),
                    ("verbose", false),
                ],
                ROOTS,
            ],
            batch::run,
        ),
        "commands" => (
            &[&[("json", false), ("menu", true), ("search", true)]],
            commands,
        ),
        "formats" => (&[&[("json", false)]], list_formats),
        "render" => (
            &[
                &[
                    ("out", true),
                    ("max-size", true),
                    ("region", true),
                    ("background", true),
                ],
                ROOTS,
            ],
            render,
        ),
        "demo" => (&[SAVE, ROOTS], demo),
        "control" => (&[SERVER, ROOTS], control::run),
        "mcp" => (
            &[
                SERVER,
                &[
                    ("headless", false),
                    ("window", true),
                    ("window-timeout", true),
                ],
                ROOTS,
            ],
            server,
        ),
        other => return Err(unknown(other)),
    };
    let args = Args::parse(rest, known).map_err(|e| {
        usage(format!(
            "{}. See `rattlecraft-cli {name} --help`",
            e.message
        ))
    })?;
    action(&args)
}

fn unknown(name: &str) -> super::args::CliError {
    usage(format!(
        "unknown subcommand {name}. See `rattlecraft-cli --help`"
    ))
}

fn pretty(value: &Value) -> CliResult {
    let text = serde_json::to_string_pretty(value).map_err(|e| error(FAILED, e.to_string()))?;
    print(&text)
}

fn info(args: &Args) -> CliResult {
    let path = args.single_word("<in>")?;
    let session = chain::open(&args.policy()?, path)?;
    let mut value = document::info(&session, true);
    value["path"] = json!(path);
    if args.has("tree") {
        value["tree"] = document::layer_tree(&session);
    }
    pretty(&value)
}

/// `convert <in> <out>...` and `open <in> [<out>...]`.
fn convert(args: &Args, needs_output: bool) -> CliResult {
    let io = args.policy()?;
    let words = args.words();
    let (input, outputs) = words.split_first().ok_or_else(|| usage("missing <in>"))?;
    let outputs: Vec<&str> = outputs.iter().copied().chain(args.all("out")).collect();
    if needs_output && outputs.is_empty() {
        return Err(usage("missing <out>"));
    }
    let params = chain::save_params(args)?;
    chain::check_outputs(&io, &outputs)?;
    let session = chain::open(&io, input)?;
    if outputs.is_empty() {
        let mut value = document::info(&session, false);
        value["path"] = json!(input);
        return pretty(&value);
    }
    save_all(&session, &outputs, &params)
}

fn save_all(session: &StudioSession, outputs: &[&str], params: &Value) -> CliResult {
    for output in outputs {
        let (path, bytes) = chain::save(session, output, params)?;
        print(&format!("Saved {path} ({bytes} bytes)"))?;
    }
    Ok(())
}

/// Runs the steps, writes the outputs and prints the results if the user wants them.
fn finish(
    args: &Args,
    session: &mut StudioSession,
    steps: &[chain::Step],
    params: &Value,
) -> CliResult {
    let results = chain::run_all(session, steps)?;
    let outputs = args.all("out");
    if args.has("json") || outputs.is_empty() {
        let mut files = Vec::new();
        for output in outputs {
            let (path, bytes) = chain::save(session, output, params)?;
            files.push(json!({"path": path, "bytes": bytes}));
        }
        return pretty(&json!({"results": results, "files": files}));
    }
    save_all(session, &outputs, params)
}

fn run_chain(args: &Args) -> CliResult {
    let io = args.policy()?;
    let (input, steps) = chain::from_args(args, &io, true)?;
    // All checks come before the work, so a wrong last command does not waste time.
    chain::check_all(&steps)?;
    let params = chain::save_params(args)?;
    chain::check_outputs(&io, &args.all("out"))?;
    let mut session = match &input {
        Some(path) => chain::open(&io, path).map_err(|mut e| {
            let similar = catalog::similar(path);
            if !similar.is_empty() {
                e.message.push_str(&format!(
                    ". Commands with a similar name: {}",
                    similar.join(", ")
                ));
            }
            e
        })?,
        None if steps.is_empty() => return Err(usage("missing <in> or a command")),
        None => chain::new_session(&io),
    };
    finish(args, &mut session, &steps, &params)
}

fn script(args: &Args) -> CliResult {
    let io = args.policy()?;
    let text = match args.single_word("<file.jsonl>")? {
        "-" => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|e| error(INPUT, format!("cannot read stdin: {e}")))?;
            text
        }
        path => chain::read_text(&io, path)?,
    };
    let steps = chain::from_script(&text)?;
    chain::check_all(&steps)?;
    let params = chain::save_params(args)?;
    chain::check_outputs(&io, &args.all("out"))?;
    let mut session = match args.one("in")? {
        Some(path) => chain::open(&io, path)?,
        None => chain::new_session(&io),
    };
    finish(args, &mut session, &steps, &params)
}

fn demo(args: &Args) -> CliResult {
    let io = args.policy()?;
    let words = args.words();
    let outputs: Vec<&str> = words.iter().copied().chain(args.all("out")).collect();
    if outputs.is_empty() {
        return Err(usage("missing <out>"));
    }
    let params = chain::save_params(args)?;
    chain::check_outputs(&io, &outputs)?;
    let mut session = StudioSession::new_showcase_doc();
    session.io = io;
    for output in outputs {
        let (path, bytes) = chain::save(&session, output, &params)?;
        print(&format!(
            "Wrote {path} ({bytes} bytes, {} layers)",
            session.doc.layers.len()
        ))?;
    }
    Ok(())
}

fn render(args: &Args) -> CliResult {
    let io = args.policy()?;
    let words = args.words();
    let (input, output) = match (&words[..], args.one("out")?) {
        ([input], Some(output)) => (*input, output),
        ([input, output], None) => (*input, *output),
        _ => return Err(usage("render needs <in> and one --out <file.png>")),
    };
    if !Path::new(output)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        return Err(usage(
            "render writes PNG only, so the output name must end with .png",
        ));
    }
    let max = u64::from(preview::MAX_SIZE);
    let options = preview::Options {
        max_size: args
            .number("max-size", 1, max)?
            .map_or(preview::DEFAULT_SIZE, |n| n as u32),
        region: args.one("region")?.map(region).transpose()?,
        background: Background::from_name(args.one("background")?.unwrap_or("transparent"))
            .map_err(usage)?,
    };
    io.resolve_write(output).map_err(|e| error(OUTPUT, e))?;
    let session = chain::open(&io, input)?;
    let picture = preview::render(&session, &options).map_err(|e| error(FAILED, e))?;
    let path = io
        .write(output, &picture.png)
        .map_err(|e| error(OUTPUT, e))?;
    print(&format!(
        "Saved {} ({} bytes, {}x{})",
        path.display(),
        picture.png.len(),
        picture.width,
        picture.height
    ))
}

/// Reads `x,y,width,height`.
fn region(text: &str) -> CliResult<Region> {
    let numbers: Option<Vec<u32>> = text.split(',').map(|n| n.trim().parse().ok()).collect();
    match numbers.as_deref() {
        Some(&[x, y, width, height]) => Ok(Region {
            x,
            y,
            width,
            height,
        }),
        _ => Err(usage(
            "--region must be x,y,width,height in document pixels",
        )),
    }
}

fn commands(args: &Args) -> CliResult {
    let menu = args.one("menu")?;
    if menu.is_some_and(|m| catalog::list(Some(m)).is_empty()) {
        return Err(usage(format!(
            "no menu has this name. The menus are: {}",
            catalog::menus().join(", ")
        )));
    }
    let words = args.words().join(" ");
    let query = match args.one("search")? {
        Some(text) => text.to_string(),
        None => words,
    };
    let found = if query.is_empty() {
        catalog::list(menu)
    } else {
        catalog::search(&query, menu)
    };
    // A program that reads the output gets JSON, as before.
    if args.has("json") || !std::io::stdout().is_terminal() {
        return pretty(&found.iter().map(|c| catalog::describe(c, true)).collect());
    }
    let lines: Vec<String> = found
        .iter()
        .map(|c| {
            let mut text = format!("{}  ({}: {})", c.id, c.menu, c.label);
            for line in parameter_lines(&catalog::input_schema(c.id)) {
                text.push_str("\n    ");
                text.push_str(&line);
            }
            text
        })
        .collect();
    print(&lines.join("\n"))
}

/// One line of text for each parameter of a command.
fn parameter_lines(schema: &Value) -> Vec<String> {
    let required = schema["required"].as_array();
    let line = |(name, p): (&String, &Value)| {
        let mut text = format!("{name}: ");
        match (&p["enum"], &p["type"]) {
            (Value::Array(values), _) => {
                let names: Vec<String> = values.iter().map(plain).collect();
                text.push_str(&names.join(" | "));
            }
            (_, Value::String(kind)) => text.push_str(kind),
            (_, Value::Array(kinds)) => {
                text.push_str(&kinds.iter().map(plain).collect::<Vec<_>>().join(" or "));
            }
            _ => text.push_str("any value"),
        }
        match (&p["minimum"], &p["maximum"]) {
            (Value::Null, Value::Null) => {}
            (min, Value::Null) => text.push_str(&format!(" from {min}")),
            (Value::Null, max) => text.push_str(&format!(" to {max}")),
            (min, max) => text.push_str(&format!(" {min}..{max}")),
        }
        if !p["default"].is_null() {
            text.push_str(&format!(" = {}", p["default"]));
        }
        if required.is_some_and(|r| r.iter().any(|v| v == name)) {
            text.push_str(" (required)");
        }
        text
    };
    schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(line)
        .collect()
}

fn plain(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

fn list_formats(args: &Args) -> CliResult {
    if args.has("json") {
        return pretty(&formats::list().iter().map(|f| f.describe()).collect());
    }
    let mut text = format!(
        "{:<10} {:<6} {:<6} {}",
        "extension", "read", "write", "name"
    );
    for f in formats::list() {
        let yes = |b| if b { "yes" } else { "no" };
        let extension = if f.alias.is_empty() {
            f.extension.to_string()
        } else {
            format!("{}, {}", f.extension, f.alias)
        };
        text.push_str(&format!(
            "\n{extension:<10} {:<6} {:<6} {}",
            yes(f.read),
            yes(f.write),
            f.name
        ));
    }
    print(&text)
}

fn server(args: &Args) -> CliResult {
    let (read, write) = args.required_roots("mcp")?;
    if let Some(word) = args.words().first() {
        return Err(usage(format!("unexpected argument {word}")));
    }
    let mut options = ServerOptions::default();
    if let Some(n) = args.number("max-message-bytes", 1024, 1 << 30)? {
        options.max_message_bytes = n as usize;
    }
    let seconds = args.number("window-timeout", 1, 3600)?;
    let Some(program) = args.one("window")? else {
        if seconds.is_some() {
            return Err(usage("--window-timeout needs --window"));
        }
        return mcp::run_mcp_stdio_with(read, write, options).map_err(|e| error(FAILED, e));
    };
    let mut session = StudioSession::new_blank("Window", 1, 1, Rgba8::transparent());
    session.io = IoPolicy::confined(&read, &write).map_err(usage)?;
    let limit = Duration::from_secs(seconds.unwrap_or(60));
    let mut window = Window::start(program, &read, &write, limit).map_err(|e| error(FAILED, e))?;
    mcp::serve_window(
        &mut session,
        &mut window,
        std::io::stdin(),
        std::io::stdout(),
        options,
    )
    .map_err(|e| error(FAILED, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_command_parameter_has_a_line_of_text() {
        let lines = parameter_lines(&catalog::input_schema("filter.blur.gaussianBlur"));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("radius: ") && l.contains("..")),
            "{lines:?}"
        );
        for c in catalog::list(None) {
            let schema = catalog::input_schema(c.id);
            let count = schema["properties"].as_object().map_or(0, |p| p.len());
            assert_eq!(parameter_lines(&schema).len(), count, "{}", c.id);
        }
    }

    #[test]
    fn a_region_has_four_whole_numbers() {
        assert_eq!(
            region("1, 2,3,4").unwrap(),
            Region {
                x: 1,
                y: 2,
                width: 3,
                height: 4
            }
        );
        for wrong in [
            "",
            "1,2,3",
            "1,2,3,4,5",
            "-1,2,3,4",
            "a,b,c,d",
            "1.5,2,3,4",
            "99999999999,0,1,1",
        ] {
            assert!(region(wrong).is_err(), "{wrong}");
        }
    }
}
