# MCP server

## Purpose

The server lets another program control the engine with the Model Context Protocol (MCP). It
reads JSON-RPC 2.0 messages from stdin and writes answers to stdout. One line contains one
message. The server does not use the network.

```bash
rattlecraft-cli mcp --headless --automation-read-root /data/in --automation-write-root /data/out
```

Both folders must exist and must be absolute paths. The server does not start without them.
The session starts with the showcase document (960x600 pixels).

## Commands

| Tool | Parameters (range, default) | Result |
|---|---|---|
| `list_commands` | `menu`, `parameters` (false) | All commands as a JSON array |
| `search_commands` | `query` (up to 200 characters), `menu`, `limit` (1 to 100, 10) | The best commands with their parameters |
| `dispatch_command` | `id`, `params` | The result of one command |
| `run_commands` | `commands` (1 to 500 objects with `id` and `params`), `stopOnError` (true) | One result for each command |
| `get_document_info` | `histogram` (true) | Size, resolution, layers, selection, history, histogram |
| `get_layer_tree` | none | The layers as a tree, top layer first |
| `select_layer` | one of `id`, `index`, `name` | The active layer |
| `set_colors` | `foreground`, `background` | The two colors |
| `new_document` | `width`, `height` (1 to 16384), `background` (`transparent`, `white`, `black` or a color; `transparent`) | The new document |
| `open_document` | `path` | The open document |
| `save_document` | `path`, `quality` (1 to 100, 92), `scale` (1 to 1600, 100), `copy` (false) | The path and the size of the file |
| `undo`, `redo` | `steps` (1 to 1000, 1) | The number of steps |
| `paint_stroke` | `x0`, `y0`, `x1`, `y1` or `points` (1 to 10000), `radius` (1 to 250, 10), `color`, `mode` (`brush`, `pencil`, `eraser`), `hardness` (0 to 100, 75), `opacity` (0 to 100, 100), `flow` (0 to 100, 100), `spacing` (5 to 200, 20) | The changed area |
| `get_preview` | `maxSize` (16 to 2048, 1024), `region` (`x`, `y`, `width`, `height`), `background` (`checker`, `transparent`, `white`, `black`) | A PNG picture |

`tools/list` gives the JSON Schema of each tool. The resource `rattlecraft://commands/{id}`
gives the JSON Schema of one command.

Resources: `rattlecraft://document`, `rattlecraft://document/layers`,
`rattlecraft://document/preview`, `rattlecraft://commands` and `rattlecraft://formats`. A client
can subscribe to the first three. The server then sends `notifications/resources/updated` after
a change.

Prompts: `edit_image` (`request`, `path`, `output`) and `export_for_web` (`output`, `width`).

### Protocol

| Subject | Behavior |
|---|---|
| Versions | 2024-11-05, 2025-03-26 and 2025-06-18. An unknown version gives 2025-06-18. A missing version gives 2024-11-05 |
| Batches | Only in 2025-03-26, up to 1000 messages. The other versions give the error -32600 |
| Notifications | They never have an answer |
| `ping`, `initialize` | The server answers at once, also while a tool runs |
| Cancellation | `notifications/cancelled` stops a request that waits, and stops `run_commands` between two commands. A cancelled request has no answer |
| Progress | `run_commands` sends `notifications/progress` if the request has `_meta.progressToken` |
| Tool errors | A tool that fails gives a result with `isError: true`. The text names the wrong parameter |

| Error code | Cause |
|---|---|
| -32700 | The line is not valid JSON |
| -32600 | The message is not a valid request, is too long, or comes before `initialize` |
| -32601 | Unknown method |
| -32602 | Unknown tool, or wrong arguments of a tool or a method |
| -32603 | The engine stopped unexpectedly. The document returns to the state before the call |
| -32002 | Unknown resource |

### An open window

`rattlecraft-cli mcp --window <path of RattleCraft>` with both root options starts the window as a child
process with `--control`, and sends the tool calls to it. A client then works in the open window. The
seven tools with the names `window_…` in [cli.md](cli.md) are then also in the tool list.

- The server waits 60 seconds for the answer to a call. `--window-timeout` changes this time.
- A problem of the window is a tool error, for example "The window is closed".
- The window ends with the server. If a document has changes, the window first writes the automatic copy.
  The server waits up to 30 seconds for this and then stops the window. The next start of the window
  offers the copy, but save the document before that.
- A cancelled call stops the wait of the server. The window completes the command.

### Decisions

- The server checks the type and the range of the parameters of the base commands. The base
  commands themselves ignore a parameter with a wrong type.
- `save_document` refuses an unknown file extension. The base commands `file.save` and
  `file.export.exportAs` write PNG data for such a name.

## Session state

The server uses `StudioSession::io` for all files. It sets
`session.io = IoPolicy::confined(read_root, write_root)`. The modules below are public, so the
user interface can use them.

| Function | Use |
|---|---|
| `mcp::serve(session, input, output, options)` | Runs the server on any input and output |
| `mcp::catalog::{find, list, menus, search, similar, input_schema, describe}` | Command search and parameters |
| `mcp::run::check(id, params)` | Checks parameters without a session |
| `mcp::run::run_command(session, id, params)` | Runs a command. A command that fails does not change the document |
| `mcp::tools::{find, check_step, execute}` | Runs a tool or a command by its name |
| `mcp::document::{info, layer_list, layer_tree, fingerprint}` | Document state as JSON, and a number that changes with the document |
| `mcp::preview::render(session, options)` | A small PNG picture of the document or of a region |
| `mcp::paint::paint(session, stroke, cancelled)` | Paints a stroke with many points |
| `mcp::formats::{list, can_write, check_output}` | The file formats |

## File formats

The server reads and writes the formats of the engine. The resource `rattlecraft://formats`
gives the list. An export has the format of its file extension.

## Checks

| Check | Result |
|---|---|
| Unit tests of `mcp` (`cargo test --lib mcp::`) | 75 passed, 0 failed |
| Defaults and types in `base_params.json` against the dispatcher in `session.rs` | 128 compared, 0 differences |
| The old server with a test program for paths | 8 files outside the write root and 1 read outside the read root |

`rust-engine/tests/mcp_server.rs` runs every command of the catalog through the real program.
It uses absolute paths, relative paths, `..` and links, and then compares all folders outside
the write root. `tests/test_mcp.py` checks the server from Python. These two tests are new.
They did not run yet when this page was written.

## Performance

Not measured.

## Limits

- A message can have 4 MiB. `--max-message-bytes` changes this limit.
- The server has one document. Requests run one after the other.
- The server cannot stop one command while it runs.
- The preview has at most 2048 pixels on its longest side.
- `StudioSession::io` limits only the files of the engine. It is not a sandbox for the process.
