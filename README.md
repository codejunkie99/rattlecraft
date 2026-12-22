# RattleCraft

RattleCraft is a layered image editor. It has an engine in Rust, a command-line program, a server
for the Model Context Protocol (MCP), and a desktop window for the Rune framework
(`anomalyco/rune`). A part of the engine comes from source code in the language Rattle (`.rt`).
The features and the command names are inspired by
[`storytold/photocraft`](https://github.com/storytold/photocraft).

![The window of RattleCraft](docs/window/main.png)

| | |
|---|---|
| ![Layer style](docs/window/layer-style.png) | ![Camera Raw](docs/window/camera-raw.png) |
| ![Timeline](docs/window/timeline.png) | ![3D](docs/window/scene3d.png) |
| ![Curves](docs/window/curves.png) | ![Light colors](docs/window/light.png) |

**State of this version.** The test report [`docs/TEST_REPORT.md`](docs/TEST_REPORT.md) shows which
tests ran and their results. The pages of the areas can be older than this report. Read the section
[Limits](#limits) before you use the program for important work.

## Parts

| Folder | Contents |
| --- | --- |
| `crates/` | The core in Rattle: 17 crates, 8,967 lines. It uses whole numbers only |
| `rust-engine/src/rt_core/` | The Rust copy of 15 of these crates. `tools/rattle_to_rust.py` makes it. Do not edit it |
| `rust-engine/src/studio5/` | 25 areas of the engine, for example layers, filters, type, PSD files and the timeline |
| `rust-engine/src/mcp/` | The MCP server |
| `rust-engine/src/bin/` | The command-line program `rattlecraft-cli` |
| `rune-app/` | The desktop window |
| `tools/ui-harness/` | A test double for Rune. It compiles and draws the window without the framework |
| `verification/` | Theorems in the proof language AnTT |

The [index of the areas](docs/studio5/README.md) has one page for each area, with its commands,
parameters, file formats and limits. [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) shows how the
parts work together. [`docs/UI_DESIGN.md`](docs/UI_DESIGN.md) describes the window.
[`docs/PARITY.md`](docs/PARITY.md) compares the functions with the public statements about PhotoCraft.
[`docs/BENCHMARK.md`](docs/BENCHMARK.md) has the speed of the engine and the steps for a comparison with Photoshop.

## Build and run

The work on this version used Rust 1.97. Older versions are not tested. The first build gets the
libraries from crates.io.

```bash
# Engine, command-line program and MCP server
cargo build --release --locked --manifest-path rust-engine/Cargo.toml
cargo test --locked --manifest-path rust-engine/Cargo.toml
python3 tests/test_mcp.py
```

```bash
CLI=rust-engine/target/release/rattlecraft-cli
$CLI --help
$CLI commands                                        # all commands with their parameters
$CLI formats                                         # all file formats
$CLI info examples/sierra_dusk.psd
$CLI convert examples/sierra_dusk.psd out.png
$CLI run examples/sierra_dusk.png filter.blur.gaussianBlur --params '{"radius": 4}' --out blur.png
```

[`docs/studio5/cli.md`](docs/studio5/cli.md) and [`docs/studio5/mcp.md`](docs/studio5/mcp.md)
describe all options.

### The window

The window needs a checkout of Rune in the folder `rune-upstream` next to this repository, and the
Rust version that Rune names in `rust-toolchain.toml` (1.99.1). [`docs/PACKAGING.md`](docs/PACKAGING.md)
has all steps:

```bash
cargo +1.99.1 build --release --manifest-path rune-app/Cargo.toml
```

The same page has the commands for `RattleCraft.app`, a DMG file, a `.deb` file and a ZIP file for Windows.

Without Rune, the test double compiles the same source files, runs their tests and writes pictures:

```bash
cargo test --locked --workspace --manifest-path tools/ui-harness/Cargo.toml
cargo build --locked --manifest-path tools/ui-harness/Cargo.toml
tools/ui-harness/target/debug/ui-harness render all --out out --size 1440x900 --scale 1
```

### Checks that need only Python

```bash
python3 tools/check_crates.py             # crates.txt and BUILD.bazel agree with crates/
python3 tools/rattle_to_rust.py --check   # rt_core is the output of the tool
python3 -I tools/check_proofs.py          # tests of the theorems with numbers. This is not a proof
```

## Limits

- **Window:** The tests of the window use the test double. The window with the real Rune drew all 172 test states on
  Linux without a display. In 170 of them, less than 1 % of the pixels differ from the test double. Nobody used the
  window on a real display yet.
- **Proofs:** The program `antt` accepts all 244 theorems. They are about formulas, and they do not
  prove the complete Rust code. [`docs/studio5/verification.md`](docs/studio5/verification.md) has the
  limits.
  [`verification/VERIFICATION.md`](verification/VERIFICATION.md) has the details and the commands.
- **Systems:** The work ran on Linux x86-64. Nobody tested macOS or Windows.
  [`.github/workflows/ci.yml`](.github/workflows/ci.yml) defines tests for the three systems. This
  version of the workflow did not run yet.
- **`bin/rattle-craft`:** This small program for Linux x86-64 comes from the earlier version. The
  Rattle compiler made it from `crates/` with the option `--unproved`. It does not contain the
  functions of the 25 areas.
- **Rattle sources:** The Rust compiler and the tests check the generated copies of `crates/`. The Rattle compiler did
  not run on the changes of this version, because it needs hours.
- **Image analysis and neural networks:** All methods run on the local computer. The selection and
  the removal of objects use classical algorithms. The only trained model is for super resolution.
- **Pictures:** `docs/window/` shows the window of this version, drawn by the real Rune. `docs/screenshots/` shows the
  window of the earlier version.

## License and sources

The packages have the license Apache-2.0. [`ATTRIBUTION.md`](ATTRIBUTION.md) names the specifications,
the fonts, the icons and the other projects.
