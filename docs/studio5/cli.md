# Command-line program

## Purpose

`rattlecraft-cli` runs the engine without a user interface. It converts files, runs commands on
one file or on a folder, and serves other programs.

## Commands

| Subcommand | Options | Result |
|---|---|---|
| `info <in>` | `--tree` | Size, layers and histogram as JSON |
| `convert <in> <out>...` | `--out`, `--quality`, `--scale` | One file for each output |
| `open <in> [<out>...]` | as `convert` | As `convert`. Without an output: the document as JSON |
| `run [<in>] <command> [--params <json or @file>] ...` | `--cmd`, `--out`, `--json`, `--quality`, `--scale` | Runs the commands in their order |
| `script <file.jsonl>` or `script -` | `--in`, `--out`, `--json`, `--quality`, `--scale` | Runs one command for each line |
| `batch --in <dir> --out <dir> [<command> ...]` | `--actions`, `--script`, `--pattern`, `--recursive`, `--format`, `--name`, `--overwrite`, `--stop-on-error`, `--verbose`, `--quality`, `--scale` | Runs the commands on each file of a folder |
| `commands [<words>]` | `--search`, `--menu`, `--json` | The commands with their parameters |
| `formats` | `--json` | The file formats |
| `render <in> --out <file.png>` | `--max-size` (1 to 2048, 1024), `--region x,y,w,h`, `--background` (`transparent`, `checker`, `white`, `black`) | A small PNG picture |
| `demo <out>...` | `--quality`, `--scale` | The showcase document |
| `control [<in>]` | `--read-root` and `--write-root` (necessary), `--max-message-bytes` (4194304) | JSON requests and answers |
| `mcp` | `--automation-read-root`, `--automation-write-root`, `--max-message-bytes`, `--window`, `--window-timeout`, `--headless` | The [MCP server](mcp.md) |

`--quality` is 1 to 100 (default 92). `--scale` is 1 to 1600 percent (default 100).
`rattlecraft-cli <subcommand> --help` shows the help text.

All subcommands that use files also have `--read-root <dir>` and `--write-root <dir>`. With both
options, the program reads and writes files only in these folders. This includes the files that
a command writes itself, and the files for `--params @file`, `--script` and `--actions`.

### Steps

A step is a command id or a tool of the MCP server, for example `new_document`, `select_layer`
or `paint_stroke`. Before the first step, the program checks the names of all steps, and the
parameters of tools and filters. Other commands check their parameters when they run, and an error
then gives the exit code 1. Without an input file, the document is empty and has 1280x720 pixels.

These commands need no picture:

```sh
rattlecraft-cli run new_document --params '{"width": 640, "height": 480}' --out empty.rcraft
rattlecraft-cli run file.automate.createDroplet --params @droplet.json
rattlecraft-cli run file.automate.runDroplet --params '{"path": "invert.droplet.json", "files": ["in.png"]}'
rattlecraft-cli run plugin.install --params '{"path": "paper.rcplugin"}' plugin.list --json
rattlecraft-cli run actions.importJson --params '{"path": "actions.json"}' actions.play --params '{"action": "Invert"}'
rattlecraft-cli commands --json
```

Installed plug-ins and imported actions stay only until the program stops. Use them in the same run,
or use `control`.

A script has one JSON object on each line. Empty lines and lines with `#` at the start are
comments:

```json
{"command": "filter.blur.gaussianBlur", "params": {"radius": 4}}
{"command": "image.adjustments.invert"}
```

An action file is a JSON array of objects with `id` and `params`, or a file from
`actions.exportJson`. In the second case the program uses the first action.

### Batch

- `--pattern` can contain `*` and `?`. A comma separates two patterns.
- `--name` can contain `{stem}`, `{ext}` and `{index}`.
- Without a pattern, the program skips files that are not images.
- The program does not replace an input file without `--overwrite`.
- Two files must not have the same output.

### Control

The program reads one JSON object from each line of stdin and writes one answer for it. The requests
come from another program, so the file limits are the same as for the [MCP server](mcp.md):
`--read-root` and `--write-root` are necessary, and both folders must exist and must be absolute
paths. `--automation-read-root` and `--automation-write-root` have the same effect. Without `<in>`,
the document is empty and has 1280x720 pixels.

```json
{"id": 1, "command": "image.adjustments.invert", "params": {}}
{"id": 1, "ok": true, "result": {}}
{"id": 1, "ok": false, "error": {"code": "failed", "message": "..."}}
```

The error codes are `invalid_json`, `invalid_request`, `too_long`, `failed` and `internal`. The
answer of `get_preview` has the picture as Base64 text in `png`. Lines with the key `event` are
not answers: `ready` comes one time at the start, `changed` comes before the answer of a request
that changed the document, and `progress` comes from `run_commands`.

### Control of an open window

`RattleCraft --control --read-root <dir> --write-root <dir>` starts the window with the same channel on
its standard input and output. There is no network port. The requests work on the document of the
active tab, and a person can work in the window at the same time.

- Both folders are necessary. They limit only the requests. The person can use all files.
- The event `changed` also comes if the person changed the document after the last request.
- `new_document` and `open_document` make a new tab. A command that makes a new document, for example
  `file.open`, also makes a new tab if it is the first command of the request. Later in `run_commands`
  it gives an error, because it would replace the document of the person.
- A request that changes the document, the tab, the tool or a panel gives an error while a dialog is open
  or while the person draws.
- At the end of the input the window closes. If a document has changes, the window stays open. It writes
  the automatic copies of these documents and then sends the event `end`. After this event, the other
  program can stop the window. `copies_failed` is the number of copies that the window could not write.
- In a browser and without a window, `--control` has no effect.

| Request | Parameters | Result |
|---|---|---|
| `window_state` | none | Tab, tool, panels, zoom, and if a dialog is open |
| `window_list_tabs` | none | The open documents |
| `window_select_tab` | `index` | The open documents |
| `window_open_file` | `path` in the read root | The open documents, with the new tab |
| `window_select_tool` | `tool`, for example `Brush` | The open documents and the tool |
| `window_show_panel` | `panel`, for example `History` | The open documents and the tool |
| `window_read_messages` | none | The messages that the window shows now |

No request gives a picture of the window. `get_preview` gives a picture of the document.

### Exit codes

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | An operation failed |
| 2 | Wrong use, for example an unknown command or a wrong parameter |
| 3 | An input cannot be read |
| 4 | An output cannot be written |

Errors go to stderr.

### Decisions

- The old syntax (`run <in> --cmd <id> --params <json> --out <out>`, `batch --actions`,
  `mcp --headless`) still works. A wrong use now gives the code 2, not 1.
- `commands` prints JSON if stdout is not a terminal, as before. Each entry now also has the
  schema of its parameters in `inputSchema`.
- `batch` continues after a file that fails. The exit code is then 1.

## Session state

The program has no state between two runs. It uses `StudioSession::open_path`,
`StudioSession::save_path` and the modules in [mcp.md](mcp.md).

## File formats

`rattlecraft-cli formats` shows the formats that the engine can read and write. The program
refuses an output with an unknown extension before it starts the work.

## Checks

`rust-engine/tests/cli.rs` runs the real program: the help texts, the old syntax, all formats,
chains, scripts, batch, render, exit codes, roots and control. The result is in the
[test report](../TEST_REPORT.md).

## Performance

Not measured.

## Limits

- `render` writes PNG only.
- A script file or an action file can have 64 MiB.
- `batch --recursive` reads up to 32 levels of folders and does not follow links to folders.
- `batch` works on one file at a time.
