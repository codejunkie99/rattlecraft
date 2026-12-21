# RattleCraft

A clean-room layered photo editor inspired by [`storytold/photocraft`](https://github.com/storytold/photocraft), combining a pure Anthropic **Rattle** (`.rt`) core (`17` crates), **AnTT** (`.antt`) formal verification (`80` theorems across `7` pillars), layered PSD + flat codecs / CLI / root-confined MCP compiled at `-O3` via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`), and a native GPU desktop UI built with **`anomalyco/rune`** (Rune by OpenCode).

![RattleCraft Sierra Dusk Showcase](examples/sierra_dusk.png)

### Rune GPU UI Previews
| ProMedium (default) | Layer Style (`fx`) Dialog | Liquify Studio |
| --- | --- | --- |
| ![ProMedium](docs/screenshots/default.png) | ![Layer Style](docs/screenshots/layer_style.png) | ![Liquify](docs/screenshots/liquify.png) |

| Color Range Mask Preview | 2D HSV Color Picker | Before/After Split + Navigator |
| --- | --- | --- |
| ![Color Range](docs/screenshots/color_range.png) | ![Color Picker](docs/screenshots/color_picker.png) | ![Compare & Navigator](docs/screenshots/compare_nav.png) |

| Guides, Marching Ants & Task Bar | AnTT Proofs (80 Theorems) | ProLight Theme |
| --- | --- | --- |
| ![Guides & Marching Ants](docs/screenshots/guides_ants.png) | ![AnTT Proofs](docs/screenshots/proofs.png) | ![ProLight](docs/screenshots/light.png) |

## Highlights

| Layer | Implementation | Verified Metrics |
| --- | --- | --- |
| **Pure Rattle core** (`crates/`, 17 crates) | `#![total]`, zero libc, zero `std`/`String`; `unsafe` isolated strictly in `crates/os` (`geom`, `color`, `raster`, `doc`, `algo`, `retouch`, `protools`, `colormode`, `paint`, `vector`, `compose`, `format`, `psd`, `presets`, `engine`, `os`, `cli`) | `8,834` LOC · Stage-0 ELF `bin/rattle-craft` (`1.7 MB`, `0` uncompiled functions, `0` NEEDED libs, exports `.png`/`.ppm`/`.bmp`/`.psd`/`.rcraft`) |
| **AnTT formal proofs** (`verification/`) | 7 verification pillars (`Geom`, `Color`, `Raster`, `Algo`, `Compose`, `Format`, `ProParity`) | `618` LOC · `107/107` admitted · `80` theorems · `0` holes · `0` warnings · `antt-core --kernel both` **`passed`** (`1,426` items, `170` `nat`, `axioms: none`) |
| **Native Rust engine** (`rust-engine/`) | `#![forbid(unsafe_code)]`, transpiled `rt_core` (`8,358` LOC) + `studio_fx.rs` + thin adapters (`psd.rs`, `tools_ext.rs`, `pro_tools.rs`, `color_modes.rs`, `formats_pro.rs`), TrueType (`fontdue`), 10 codecs, MCP | `4,633` hand-written Rust LOC · `161` PhotoCraft-compatible commands (`0` missing across engine + UI) · `7/7` unit tests · MCP end-to-end verified |
| **Rune GPU UI** (`rune-app/`) | `#![forbid(unsafe_code)]`, 4 Photoshop 2026 palettes, **35** live tools, **10** inspector tabs, **9** menus, Layer Style (`fx`), Liquify Studio, Color Range, 2D HSV Color Picker, Guides & Snap, real contour Marching Ants, Contextual Task Bar, Before/After Split Compare, Navigator minimap, Curves Spline, Free Transform, Bézier Pen, inline Type, Print PDF, RAW, Shortcuts (`⌘/`) | `7,595` LOC · 16-step exhaustive headless E2E test passed · 35+ UI scenes rendered & visually inspected |

## Platform Support (macOS & Linux)

- **macOS (Apple Silicon & Intel)**: `RattleCraft` (`rune-app/`) and `rattlecraft-cli` (`rust-engine/`) are pure safe Rust and **build natively on macOS** (`anomalyco/rune` enables `metal-backend` and `macos-standard-menus` by default). Note that `rune-app/Cargo.toml` points at `/home/antigravity/rune-upstream` — repoint those two path deps to your local clone of `anomalyco/rune` when building off this VM.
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

# Run exhaustive 16-step UI end-to-end test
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
./bin/rattle-craft demo /tmp/stage0_demo.psd
```

### 4. AnTT Formal Verification Suite
```bash
TMP=$(mktemp -d)
XDG_CACHE_HOME="$TMP" ANTT_CACHE_DIR="$TMP" /home/antigravity/rattle-upstream/antt/target/release/antt check verification
/home/antigravity/rattle-upstream/antt/target/release/antt-core --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite "$TMP"
rm -rf "$TMP"
```

See [`verification/VERIFICATION.md`](verification/VERIFICATION.md) for all 80 theorems and [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the L0–L7 layer design.

## Features Implemented End-to-End

- **35 Interactive Tools**: Move (`V`), Rect/Ellipse Marquee (`M`), Lasso / Magnetic Lasso (`L`), Magic Wand (`W`), Crop (`C` with Rule-of-Thirds & 8 handles), Eyedropper / Ruler (`I`), Spot Healing / Healing Brush / Patch / Red Eye (`J`), Brush / Mixer Brush / Color Replace (`B`), Pencil (`N`), Art History (`Y`), Clone Stamp (`S`), Eraser / Magic Eraser (`E`), Blur / Sharpen / Smudge (`R`), Dodge / Burn / Sponge (`O`), Paint Bucket / Gradient (`G`), Pen (`P`, editable cubic Bézier anchors & tangent handles), Shape (`U`), Type (`T`, inline canvas editing + caret), Free Transform (`⌘T`, live bounding box + corner scale + rotation knob), Hand (`H`, 4-direction panning), Zoom (`Z`), plus Quick Mask (`Q`).
- **10 Inspector Tabs**: `Props` (incl. Smart Objects & Smart Filters + Character/Paragraph), `Color` (incl. `.aco` Swatches + clickable 2D HSV Color Picker), `Hist` (RGB/Lum/R/G/B scope), `Chan` (RGB/Gray/CMYK/Lab/Indexed/Bitmap, 8/16/32F HDR, EV exposure, ACES/Reinhard tonemap, eye toggles & solo), `Paths` (editable cubic Bézier CRUD + stroke/fill/→select), `Brush` (`.abr` presets + spacing/flow/roundness/jitter/scatter/wet dynamics), `Preset` (`.grd` gradients, `.pat` patterns, 5 safe deterministic plugins), `Vars` (Variables, Data Sets, **Batch Export All PNGs**), `History` (clickable jump), and `Actions` (record/play/clear).
- **Flagship Interactive Modals & Canvas Overlays**:
  - **Layer Style (`fx`) Dialog**: Live-preview Drop Shadow, Outer Glow, Stroke, and Color Overlay with color swatches, `Clear All FX`, and `OK`/`Cancel` rollback.
  - **Liquify Studio (`⇧⌘X`)**: Interactive canvas brush with **Forward Warp**, **Bloat**, **Pucker**, **Twirl CW**, **Reconstruct**, Size, Strength, and Reset Mesh.
  - **Color Range (`Select → Color Range…`)**: Live soft-falloff black/white mask preview with Fuzziness, Invert, and Sample FG.
  - **2D HSV Color Picker**: Draggable Saturation-Value square + Hue rainbow bar with live `Hex`, `RGB`, `HSL`, `CMYK`, and `Lab` readouts + `+ Add to Swatches`.
  - **Curves Spline Editor (`⇧⌘M`)**: Monotone cubic Hermite LUT editor across `RGB`/`R`/`G`/`B`.
  - **Real Contour Marching Ants & Contextual Task Bar**: Alternating black/white dashed boundary extracted from actual `Mask8` selections + floating `Invert | Feather | Color Range | Fill FG | Mask | Transform | Deselect` bar.
  - **Guides & Snap (`⌘;` / `⇧⌘;`)**: Cyan horizontal/vertical alignment guides + grid/guide snapping.
  - **Before / After Split Compare (`\`) & Navigator Minimap**: Draggable split wipe vs initial state + floating live thumbnail minimap with red viewport box.
  - **Print / PDF 1.4 (`⌘P`)**, **RAW/DNG RGGB Bayer**, **Command Palette (`⌘K`)**, **Keyboard Shortcuts (`⌘/`)**, **34 Blend Modes**, and **Layer drag-and-drop reordering**.
- **10 Image Formats + Adobe Presets**: `.rcraft`, layered `.psd`, PNG, JPEG, WebP, BMP, TGA, TIFF, QOI, PPM, plus `.aco`, `.grd`, `.pat`, `.abr`, `RCRAW`/TIFF-DNG, and valid `%PDF-1.4`.

## Honest Scope Notes

- **Language breakdown** (excluding generated `rt_core`): `8,834` lines pure Rattle (`.rt`, `17` crates, **`65.6%`** of the engine / **`41.9%`** of the full desktop app), `618` lines AnTT proofs (`.antt`, `9` modules), `4,633` lines hand-written safe Rust engine (`studio_fx.rs`, `session.rs`, `codecs_io.rs`, `text_engine.rs`, `mcp.rs`, CLI, and thin `rt_core` adapters), and `7,595` lines Rust/`anomalyco/rune` GPU UI (`rune-app/`).
- Upstream `storytold/photocraft` spans `5,280` `.rs` files / `1,455,861` lines across 24 crates (including niche subsystems such as video timeline, 3D rendering, IPP hardware print queues, and arbitrary native `.so`/`.dylib` plugin loading). RattleCraft implements the complete interactive layered photo-editing studio workflow cleanly end-to-end with zero dead buttons or stubbed catalog commands.
- The standalone Stage-0 ELF binary (`bin/rattle-craft`) is compiled with `--unproved` (`stage0.sh --unproved`) for Linux `x86_64` only; the 80 mathematical laws are proved separately in AnTT (`verification/`).
