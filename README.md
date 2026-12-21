# RattleCraft

A clean-room layered photo editor inspired by [`storytold/photocraft`](https://github.com/storytold/photocraft), authored with its core in Anthropic's **Rattle** (`.rt`), mathematical invariants formally proved in **AnTT** (`.antt`), layered PSD + flat codecs / CLI / root-confined MCP compiled at `-O3` via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`), and a native GPU desktop UI built with **`anomalyco/rune`** (Rune by OpenCode).

![RattleCraft Sierra Dusk Showcase](examples/sierra_dusk.png)

### Rune GPU UI Previews
| ProMedium (default) | ProDark + Histogram | ProLight |
| --- | --- | --- |
| ![ProMedium](docs/screenshots/default.png) | ![ProDark](docs/screenshots/pro_dark.png) | ![ProLight](docs/screenshots/light.png) |

| Pen Path + Ruler | Quick Mask | Layer Menu (all 33 items) |
| --- | --- | --- |
| ![Pen & Ruler](docs/screenshots/pen_ruler.png) | ![Quick Mask](docs/screenshots/quick_mask.png) | ![Layer Menu](docs/screenshots/menu.png) |

## Highlights

| Layer | Implementation | Verified Metrics |
| --- | --- | --- |
| **Pure Rattle core** (`crates/`, 12 crates) | `#![total]`, zero libc, zero `std`/`String`; `unsafe` isolated strictly in `crates/os` | `4,691` LOC · Stage-0 ELF `bin/rattle-craft` (`984 KB`, `0` uncompiled functions, `0` NEEDED libs) |
| **AnTT formal proofs** (`verification/`) | 6 verification pillars (`Geom`, `Color`, `Raster`, `Algo`, `Compose`, `Format`) | `502` LOC · `88/88` admitted · `63` theorems · `0` holes · `0` warnings · `antt-core --kernel both` **`passed`** (`1,388` items, `axioms: none`) |
| **Native Rust engine** (`rust-engine/`) | `#![forbid(unsafe_code)]`, transpiled `rt_core` (`4,292` LOC) + `tools_ext`/`pro_tools`/`color_modes`/`formats_pro`, layered `8BPS` v1 PSD, TrueType (`fontdue`), 10 codecs + `.aco`/`.grd`/`.pat`/`.abr`/RAW/PDF 1.4/Plugin ABI | `161` PhotoCraft-compatible commands (`0` missing) · `7/7` unit tests · MCP end-to-end verified |
| **Rune GPU UI** (`rune-app/`) | `#![forbid(unsafe_code)]`, 4 authentic Photoshop 2026 palettes, **35** live tools, **10** inspector tabs, **9** menus, editable cubic Bézier Pen, Free Transform gizmo, inline Type editing, interactive Curves Spline, Print PDF, RAW modal | 15-step exhaustive headless E2E test passed · 30+ UI scenes rendered & visually inspected |

## Platform Support (macOS & Linux)

- **macOS (Apple Silicon & Intel)**: `RattleCraft` (`rune-app/`) and `rattlecraft-cli` (`rust-engine/`) are pure safe Rust and **build natively on macOS** (`anomalyco/rune` enables `metal-backend` and `macos-standard-menus` by default). Note that `rune-app/Cargo.toml` points at the local checkout `/home/antigravity/rune-upstream` — on your Mac, point those two path deps to your local clone of `anomalyco/rune`.
- **Linux only**: the standalone zero-libc Stage-0 ELF binary [`bin/rattle-craft`](bin/rattle-craft) targets `x86_64-linux` direct syscalls (`crates/os/src/lib.rt`).

## Build & Run

### 1. Native Rune GPU Desktop UI
```bash
# Lean release build
cargo build --release --manifest-path rune-app/Cargo.toml
./rune-app/target/release/RattleCraft

# Build with Rune headless tooling (--snap / --tree / --scene)
cargo build --release --features tooling --manifest-path rune-app/Cargo.toml
./rune-app/target/release/RattleCraft --scene default --snap out/shots/default.png --scale 1

# Run exhaustive 15-step UI end-to-end test
cargo test --release --manifest-path rune-app/Cargo.toml
```

### 2. Native Rust Engine, CLI & Root-Confined MCP Server
```bash
cargo test --manifest-path rust-engine/Cargo.toml
cargo build --release --manifest-path rust-engine/Cargo.toml

# Generate showcase composition (.rcraft / .psd / .png / .jpg / .webp / .bmp / .tga / .tiff / .qoi / .ppm)
./rust-engine/target/release/rattlecraft-cli demo examples/sierra_dusk.rcraft
./rust-engine/target/release/rattlecraft-cli demo examples/sierra_dusk.psd
./rust-engine/target/release/rattlecraft-cli demo examples/sierra_dusk.png

# Inspect catalog (161 commands) or run batch pipelines
./rust-engine/target/release/rattlecraft-cli commands
./rust-engine/target/release/rattlecraft-cli info examples/sierra_dusk.rcraft

# Root-confined stdio JSON-RPC 2.0 MCP server (refuses startup without explicit roots)
./rust-engine/target/release/rattlecraft-cli mcp --headless \
  --automation-read-root /abs/path/in \
  --automation-write-root /abs/path/out

python3 tests/test_mcp.py
```

### 3. Standalone Zero-Libc Pure Rattle ELF (`bin/rattle-craft`, Linux x86-64)
```bash
./bin/rattle-craft --version
./bin/rattle-craft --self-test
./bin/rattle-craft demo /tmp/stage0_demo
```

### 4. AnTT Formal Verification Suite
```bash
TMP=$(mktemp -d)
XDG_CACHE_HOME="$TMP" ANTT_CACHE_DIR="$TMP" /home/antigravity/rattle-upstream/antt/target/release/antt check verification
/home/antigravity/rattle-upstream/antt/target/release/antt-core --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite "$TMP"
rm -rf "$TMP"
```

See [`verification/VERIFICATION.md`](verification/VERIFICATION.md) for all 63 theorems and [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the L0–L7 layer design.

## Features Implemented End-to-End

- **35 Interactive Tools**: Move (`V`), Rect/Ellipse Marquee (`M`), Lasso / Magnetic Lasso (`L`), Magic Wand (`W`), Crop (`C` with Rule-of-Thirds & 8 handles), Eyedropper / Ruler (`I`), Spot Healing / Healing Brush / Patch / Red Eye (`J`), Brush / Mixer Brush / Color Replace (`B`), Pencil (`N`), Art History (`Y`), Clone Stamp (`S`), Eraser / Magic Eraser (`E`), Blur / Sharpen / Smudge (`R`), Dodge / Burn / Sponge (`O`), Paint Bucket / Gradient (`G`), Pen (`P`, editable cubic Bézier anchors & tangent handles), Shape (`U`), Type (`T`, inline canvas editing + caret), Free Transform (`⌘T`, live bounding box + corner scale + rotation knob), Hand (`H`, 4-direction panning), Zoom (`Z`), plus Quick Mask (`Q`).
- **10 Inspector Tabs**: `Props` (incl. Smart Objects & Smart Filters + Character/Paragraph), `Color` (incl. `.aco` Swatches), `Hist` (RGB/Lum/R/G/B scope), `Chan` (RGB/Gray/CMYK/Lab/Indexed/Bitmap modes, 8/16/32F HDR, EV exposure, ACES/Reinhard tonemap, channel eye toggles & solo), `Paths` (editable cubic Bézier CRUD + stroke/fill/→select), `Brush` (`.abr` presets + spacing/flow/roundness/jitter/scatter/wet dynamics), `Preset` (`.grd` gradients, `.pat` patterns, 5 safe deterministic plugins), `Vars` (Variables & Data Sets binding/apply), `History` (clickable jump), and `Actions` (record/play/clear).
- **161 Live Commands (`0` missing handlers)**: 9 menus, multi-word Command Palette (`⌘K`), interactive monotone cubic Hermite Curves Spline modal (`RGB`/`R`/`G`/`B`), live preview Filter dialogs, Print / PDF 1.4 export modal (`⌘P`, paper presets/orientation/scale/DPI/crop marks), RAW/DNG RGGB Bayer demosaic modal, Layer drag-and-drop reordering, native OS `tx.open_file` picker button, and 34 blend modes.
- **4 Authentic Photoshop 2026 Palettes**: `ProMedium` (default), `ProDark`, `ProLightGray`, `ProLight` — decoded to linear sRGB via IEC 61966-2-1 LUT for `rune::Color`.
- **10 Image Formats + Adobe Presets + PDF/RAW**: `.rcraft`, layered `.psd`, PNG, JPEG, WebP, BMP, TGA, TIFF, QOI, PPM, plus `.aco`, `.grd`, `.pat`, `.abr`, `RCRAW`/TIFF-DNG, and valid `%PDF-1.4`.

## Examples

- `examples/sierra_dusk.rcraft` — 9-layer native showcase document (`.rcraft`)
- `examples/sierra_dusk.psd` — 9-layer Adobe Photoshop `8BPS` v1 export
- `examples/sierra_dusk.png` — Flattened PNG showcase output
- `examples/stage0_demo.png` — Output rendered by the standalone zero-libc Stage-0 Rattle ELF

## Honest Scope Notes

- Upstream `storytold/photocraft` spans `5,280` `.rs` files / `1,455,861` lines across 24 crates (including niche subsystems such as video timeline, 3D rendering, IPP hardware print queues, and arbitrary native `.so`/`.dylib` plugin loading). RattleCraft covers the full interactive layered photo editor workflow cleanly end-to-end with zero dead buttons or stubbed catalog commands.
- The standalone Stage-0 ELF binary (`bin/rattle-craft`) is compiled with `--unproved` (`stage0.sh --unproved`) for Linux `x86_64` only; the 63 mathematical laws are proved separately in AnTT (`verification/`).
- The pure Rattle core (`crates/*.rt`, `4,691` LOC) is transpiled to `rust-engine/src/rt_core/` (`4,292` LOC); the pro tools/modes/presets/codecs/MCP/UI extensions (`tools_ext.rs`, `pro_tools.rs`, `color_modes.rs`, `formats_pro.rs`, `psd.rs`, `codecs_io.rs`, `text_engine.rs`, `session.rs`, `mcp.rs`, and `rune-app/`) are safe Rust (`#![forbid(unsafe_code)]`).
