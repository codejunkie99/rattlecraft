# Architecture

This page shows the parts of RattleCraft and the rules between them. The
[index of the areas](studio5/README.md) has the details of each area. The results of the tests are in
the [test report](TEST_REPORT.md).

## Layers

```text
rune-app/                      Desktop window (Rune)
   |                           shell, panels, dialogs, tools, widgets
   |
rattlecraft-cli, MCP server    Programs without a window
   |                           rust-engine/src/bin/, rust-engine/src/mcp/
   |
StudioSession                  One open document with its undo history and settings
   |                           rust-engine/src/session.rs
   |
studio5: 25 areas              Commands, file formats and tools
   |                           rust-engine/src/studio5/
   |
studio_*.rs, codecs_io.rs,     Functions of the earlier versions. The base commands use them
text_engine.rs and others      rust-engine/src/
   |
rt_core                        Document model, colors, pixels and basic filters
                               rust-engine/src/rt_core/, made from crates/*.rt
```

A layer uses only the layers below it. The window, the command-line program and the server call the
same commands, so they give the same result.

## The core in Rattle

`crates/` has 17 crates with 8,834 lines in the language Rattle. They use whole numbers and no
standard library.

| Crates | Contents |
| --- | --- |
| `geom`, `color`, `raster` | Rectangles, colors, blend formulas, pixel surfaces and masks |
| `doc`, `compose` | The document model and the simple compositor |
| `algo`, `retouch`, `protools`, `paint`, `vector` | Adjustments, filters, brushes and shapes |
| `colormode`, `format`, `psd`, `presets` | Color modes, simple file formats and presets |
| `engine` | Commands and history of the small Linux program |
| `os`, `cli` | System calls and the main function of the small Linux program |

There are two ways to compile this source:

1. `tools/rattle_to_rust.py` makes `rust-engine/src/rt_core/` from all crates except `os` and `cli`.
   The option `--check` shows a difference between the source and the copy. Change only the `.rt`
   files, then run the tool.
2. The Rattle compiler makes `bin/rattle-craft`, a program for Linux x86-64 without a C library.
   `tools/rattle-stage0-build.sh` runs this compiler. It needs a checkout of Rattle.

`crates.txt` and `BUILD.bazel` list the crates and their dependencies. `tools/check_crates.py`
compares both files with the source.

## The session and the areas

`StudioSession` has the document, the undo history, the selection, the colors and the state of each
area (`session.v5.<area>`). `StudioSession::dispatch(id, params)` runs a command:

1. If an area owns the id, the area runs the command.
2. Otherwise the base session runs it.

Each area implements the trait `studio5::Area`. The trait has the functions for the command list, the
descriptions of the parameters, the dispatch, and the hooks to open and save files. The macro
`areas!` in `rust-engine/src/studio5/mod.rs` has the list of the areas. `session::command_catalog()`
gives the commands of the base and of all areas.

Rules for the code of an area:

- A command that fails does not change the document, the history or the mark for unsaved changes.
- One command makes one undo step.
- An area reads and writes files only through `session.io`.
- A result does not depend on the number of threads.
- Wrong input gives an error message and does not stop the program.

## File access

`IoPolicy` in `rust-engine/src/io_policy.rs` controls all files of a session. The window and the
command-line program have no limits by default. The MCP server always has a read root and a write
root, and does not start without them. The command-line program has the same limits with
`--read-root` and `--write-root`. The policy resolves links and `..` before it permits a path. A
session with roots does not start other programs. The policy is not a sandbox for the process.

## Shaders, plug-ins and other programs

The shader language in the area `shader` has its own compiler and runs in the engine. Three areas can
also start another program, but only in a session without roots:

- `shader` runs the program of a plug-in package. The page [shader](studio5/shader.md) has the rules.
- `motion` uses `ffmpeg` for some video formats.
- `print` uses the print system of the computer. It can also connect to a print server.

## The window

`rune-app/src` has the state (`state.rs`), the shell with the bars and docks (`shell/`), the panels
(`panels/`), the dialogs (`dialogs/`), the tools (`tools/`) and the controls (`ui/`, `widgets/`).
[`UI_DESIGN.md`](UI_DESIGN.md) has the rules for colors, type and motion.

The window compiles with the source of Rune. `tools/ui-harness` has test doubles with the same names
and types for systems without Rune. It compiles the unchanged files of `rune-app/src`, runs their tests and draws
the scenes. The page [UI test harness](studio5/ui-harness.md) describes its limits.

## Memory safety

The engine and the command-line program have `#![forbid(unsafe_code)]`. This rule does not include
the libraries that they use. In `crates/`, only `os` uses unsafe code, for system calls.

## Proofs

`verification/` has 244 theorems about whole-number formulas, for example buffer sizes and pixel
positions. The checker `antt` was not available for this version, so no proof was checked.
`tools/check_proofs.py` tests the statements with numbers, and
`rust-engine/tests/verification_formulas.rs` compares the definitions with the engine. These tests
are not proofs. The page [verification](studio5/verification.md) describes them.
