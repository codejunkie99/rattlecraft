//! A chain of commands: reading it from arguments and files, checking it, and running it.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use rattlecraft_engine::io_policy::IoPolicy;
use rattlecraft_engine::mcp::tools::{self, Content, Context};
use rattlecraft_engine::mcp::{formats, run::Failure};
use rattlecraft_engine::rt_core::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use serde_json::{Value, json};

use super::args::{Args, CliResult, FAILED, INPUT, Item, OUTPUT, error, usage};

/// The largest script file.
const MAX_SCRIPT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// A command id or a tool name.
    pub name: String,
    pub params: Value,
    /// The position for an error message, for example `line 3`.
    pub place: String,
}

impl Step {
    pub fn check(&self) -> CliResult {
        tools::check_step(&self.name, &self.params).map_err(|f| usage(self.explain(&f)))
    }

    fn explain(&self, failure: &Failure) -> String {
        let mut text = format!("{} ({}): {}", self.place, self.name, failure.message);
        if let Some(schema) = &failure.schema {
            let keys: Vec<&str> = schema["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k.as_str())
                .collect();
            if !keys.is_empty() {
                text.push_str(&format!(". Parameters: {}", keys.join(", ")));
            }
        }
        text
    }
}

/// Reads the text of a parameter file, a script or an action file.
pub fn read_text(io: &IoPolicy, path: &str) -> CliResult<String> {
    let bytes = io.read(path).map_err(|e| error(INPUT, e))?;
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err(error(
            INPUT,
            format!("{path} is larger than {MAX_SCRIPT_BYTES} bytes"),
        ));
    }
    let text =
        String::from_utf8(bytes).map_err(|_| error(INPUT, format!("{path} is not UTF-8")))?;
    Ok(text
        .strip_prefix('\u{feff}')
        .map_or(text.clone(), str::to_string))
}

/// Reads `<command> [--params <json|@file>]` pairs. `--cmd <command>` is the old form. The
/// first word that is not a command is the input file, if `with_input` is true.
pub fn from_args(
    args: &Args,
    io: &IoPolicy,
    with_input: bool,
) -> CliResult<(Option<String>, Vec<Step>)> {
    let mut input = None;
    let mut steps: Vec<Step> = Vec::new();
    let mut has_params = false;
    for item in &args.items {
        let name = match item {
            Item::Word(word) => {
                let is_step = tools::find(word).is_some()
                    || rattlecraft_engine::mcp::catalog::find(word).is_some();
                if with_input && !is_step && input.is_none() && steps.is_empty() {
                    input = Some(word.clone());
                    continue;
                }
                word
            }
            Item::Option("cmd", id) => id,
            Item::Option("params", text) => {
                let step = steps.last_mut().filter(|_| !has_params);
                let step = step.ok_or_else(|| usage("--params must follow a command"))?;
                let json = match text.strip_prefix('@') {
                    Some(path) => read_text(io, path)?,
                    None => text.clone(),
                };
                step.params = serde_json::from_str(&json).map_err(|e| {
                    usage(format!(
                        "the --params of {} are not valid JSON: {e}",
                        step.name
                    ))
                })?;
                has_params = true;
                continue;
            }
            Item::Option(..) => continue,
        };
        has_params = false;
        let place = format!("command {}", steps.len() + 1);
        steps.push(Step {
            name: name.clone(),
            params: json!({}),
            place,
        });
    }
    Ok((input, steps))
}

/// Reads one JSON object with `command` (or `id`) and `params`.
fn from_json(value: &Value, place: String) -> CliResult<Step> {
    let Some(object) = value.as_object() else {
        return Err(usage(format!("{place} must be a JSON object")));
    };
    if let Some(key) = object
        .keys()
        .find(|k| !["command", "id", "params", "enabled"].contains(&k.as_str()))
    {
        return Err(usage(format!("{place} has the unknown key `{key}`")));
    }
    let name = value["command"].as_str().or(value["id"].as_str());
    let name = name.ok_or_else(|| usage(format!("{place} has no `command`")))?;
    let params = object
        .get("params")
        .filter(|p| !p.is_null())
        .cloned()
        .unwrap_or(json!({}));
    Ok(Step {
        name: name.into(),
        params,
        place,
    })
}

/// Reads a script with one JSON object on each line. Empty lines and lines with `#` at the
/// start are comments.
pub fn from_script(text: &str) -> CliResult<Vec<Step>> {
    let mut steps = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let place = format!("line {}", i + 1);
        let value: Value = serde_json::from_str(line)
            .map_err(|e| usage(format!("{place} is not valid JSON: {e}")))?;
        steps.push(from_json(&value, place)?);
    }
    Ok(steps)
}

/// Reads a JSON array of steps, or the first action of an action file of the application.
pub fn from_actions(text: &str) -> CliResult<Vec<Step>> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| usage(format!("the actions are not valid JSON: {e}")))?;
    let list = match &value[0]["steps"] {
        Value::Array(steps) => steps,
        _ => value
            .as_array()
            .ok_or_else(|| usage("the actions must be a JSON array"))?,
    };
    list.iter()
        .filter(|step| step["enabled"] != false)
        .enumerate()
        .map(|(i, step)| from_json(step, format!("action {}", i + 1)))
        .collect()
}

pub fn check_all(steps: &[Step]) -> CliResult {
    steps.iter().try_for_each(Step::check)
}

pub fn new_session(io: &IoPolicy) -> StudioSession {
    let mut session = StudioSession::new_blank("Untitled.rcraft", 1280, 720, Rgba8::transparent());
    session.io = io.clone();
    session
}

pub fn open(io: &IoPolicy, path: impl AsRef<Path>) -> CliResult<StudioSession> {
    let mut session = new_session(io);
    session.open_path(path).map_err(|e| error(INPUT, e))?;
    Ok(session)
}

/// Runs all steps and returns their results. Notes go to stderr.
pub fn run_all(session: &mut StudioSession, steps: &[Step]) -> CliResult<Vec<Value>> {
    let mut results = Vec::new();
    for step in steps {
        let cancelled = AtomicBool::new(false);
        let mut context = Context {
            session: &mut *session,
            cancelled: &cancelled,
            progress: &mut |_, _, _| {},
        };
        let output = tools::execute(&mut context, &step.name, &step.params)
            .map_err(|f| error(FAILED, step.explain(&f)))?;
        // The first text is the result. The other texts are notes.
        if tools::find(&step.name).is_none() {
            for note in output.content.iter().skip(1) {
                if let Content::Text(text) = note {
                    eprintln!("note: {text}");
                }
            }
        }
        results.push(json!({"command": step.name, "result": output.structured}));
    }
    Ok(results)
}

/// The options for an output file.
pub fn save_params(args: &Args) -> CliResult<Value> {
    let mut params = json!({});
    for (name, max) in [("quality", 100), ("scale", 1600)] {
        if let Some(n) = args.number(name, 1, max)? {
            params[name] = json!(n);
        }
    }
    Ok(params)
}

/// Checks the format of each output before the work starts.
pub fn check_outputs(io: &IoPolicy, paths: &[&str]) -> CliResult {
    for path in paths {
        formats::check_output(Path::new(path)).map_err(usage)?;
        io.resolve_write(path).map_err(|e| error(OUTPUT, e))?;
    }
    Ok(())
}

/// Writes the document and returns the path and the size.
pub fn save(
    session: &StudioSession,
    path: impl AsRef<Path>,
    params: &Value,
) -> CliResult<(String, usize)> {
    let (path, bytes) = session
        .save_path(path, params)
        .map_err(|e| error(OUTPUT, e))?;
    Ok((path.display().to_string(), bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_has_one_step_on_each_line() {
        let text = "# comment\n\n{\"command\": \"image.adjustments.invert\"}\r\n{\"id\": \"filter.blur.gaussianBlur\", \"params\": {\"radius\": 3}}\n";
        let steps = from_script(text).unwrap();
        assert_eq!(
            (steps[0].place.as_str(), steps[1].place.as_str()),
            ("line 3", "line 4")
        );
        assert_eq!(steps[1].params, json!({"radius": 3}));
        assert_eq!(check_all(&steps), Ok(()));
        for (wrong, part) in [
            ("{", "line 1 is not valid JSON"),
            ("[]", "JSON object"),
            ("{\"params\": {}}", "no `command`"),
            ("{\"command\": \"a\", \"parms\": {}}", "`parms`"),
        ] {
            assert!(
                from_script(wrong).unwrap_err().message.contains(part),
                "{wrong}"
            );
        }
        let unknown = from_script("{\"command\": \"filter.gaussianBlur\"}").unwrap();
        assert!(
            check_all(&unknown)
                .unwrap_err()
                .message
                .contains("filter.blur.gaussianBlur")
        );
    }

    #[test]
    fn actions_have_two_forms() {
        let list =
            r#"[{"id": "image.adjustments.invert", "params": {}}, {"id": "x", "enabled": false}]"#;
        assert_eq!(from_actions(list).unwrap().len(), 1);
        let file = format!(r#"[{{"name": "Action", "steps": {list}}}]"#);
        assert_eq!(from_actions(&file).unwrap(), from_actions(list).unwrap());
        assert!(from_actions("[]").unwrap().is_empty());
        assert!(from_actions("{}").is_err() && from_actions("x").is_err());
    }
}
