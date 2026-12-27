# RattleCraft

[English](README.md) | [فارسی](README.fa.md)

RattleCraft is a photo editor with layers, written in Rust. It runs as a desktop window, as a web page, as a command-line
program, and as a server for AI agents (Model Context Protocol, MCP).

![The window of RattleCraft](docs/window/main.png)

| | |
|---|---|
| ![Layer style](docs/window/layer-style.png) | ![Camera Raw](docs/window/camera-raw.png) |
| ![Timeline](docs/window/timeline.png) | ![3D](docs/window/scene3d.png) |

## Functions

- **Documents:** layers, masks, smart objects, adjustment layers and layer styles. RGB, CMYK, Lab and gray with 8, 16 or 32 bits.
- **Files:** PSD, PSB, PNG, JPEG, TIFF, WebP, SVG, PDF and more. A Photoshop file keeps all bytes that did not change.
- **Tools:** 54 tools for painting, selection, retouch, shapes and type. The brush uses the pressure and the tilt of a pen.
- **Filters:** Camera Raw, Liquify, blur, sharpen, shaders and plug-ins.
- **Motion and 3D:** a timeline with keyframes, video and GIF export, and 3D layers with materials and texture painting.
- **Color and print:** ICC profiles, soft proof and printing.
- **Automation:** 1,007 commands with JSON parameters, recorded actions and batch work.

All work stays on your computer. The program uses the network only to print.

## Start

You need Rust 1.97 or later.

### Command line and MCP server

```bash
cargo build --release --locked --manifest-path rust-engine/Cargo.toml
rust-engine/target/release/rattlecraft-cli convert examples/sierra_dusk.psd out.png
rust-engine/target/release/rattlecraft-cli run examples/sierra_dusk.png filter.blur.gaussianBlur --params '{"radius": 4}' --out blur.png
```

`rattlecraft-cli --help` shows all subcommands. The pages [cli.md](docs/studio5/cli.md) and [mcp.md](docs/studio5/mcp.md) describe them.

### Desktop window

The window uses the framework [Rune](https://github.com/anomalyco/rune), which needs Rust 1.99.1. Put Rune next to this repository:

```bash
git clone https://github.com/anomalyco/rune.git ../rune-upstream
git -C ../rune-upstream checkout 22b484a2f18bfcabee83166f44f3e084381db019
cargo +1.99.1 run --release --manifest-path rune-app/Cargo.toml
```

[PACKAGING.md](docs/PACKAGING.md) has the packages for macOS, Windows and Linux. [web.md](docs/studio5/web.md) has the web page.

### Tests

```bash
cargo test --locked --manifest-path rust-engine/Cargo.toml
cargo test --locked --workspace --manifest-path tools/ui-harness/Cargo.toml   # the window, without Rune
```

CI runs the tests on Linux, macOS and Windows.

## Documents

| Page | Contents |
|---|---|
| [Areas](docs/studio5/README.md) | The 25 areas of the engine with their commands, file formats and limits |
| [Architecture](docs/ARCHITECTURE.md) | The folders, the parts and how they work together |
| [Parity](docs/PARITY.md) | Comparison with PhotoCraft |
| [Test report](docs/TEST_REPORT.md) | The tests and their results |
| [Benchmark](docs/BENCHMARK.md) | The speed of the engine |
| [Verification](docs/studio5/verification.md) | The proofs of 244 theorems about the formulas of the engine |

## Limits

- The tests run the window without a display. Nobody used this version with a real pen or a real printer.
- Direct printing does not work on Windows. Save a PDF file there.
- The proofs are about formulas. They do not prove the complete program.
- Some functions are only partial. [PARITY.md](docs/PARITY.md) names each gap.

## License

Apache-2.0. [ATTRIBUTION.md](ATTRIBUTION.md) names the fonts, the icons, the specifications and the other projects.
[PhotoCraft](https://github.com/storytold/photocraft) inspired the functions and the names of the commands.
