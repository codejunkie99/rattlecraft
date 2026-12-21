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
| **Native Rust engine** (`rust-engine/`) | `#![forbid(unsafe_code)]`, transpiled `rt_core` (`4,292` LOC) + `tools_ext`, layered `8BPS` v1 PSD, TrueType typography (`fontdue`), 10 formats, CLI & MCP | `3,656` hand-authored LOC · `118` PhotoCraft-compatible commands · `4/4` unit tests · MCP end-to-end verified |
| **Rune GPU UI** (`rune-app/`) | `#![forbid(unsafe_code)]`, 4 authentic Photoshop 2026 palettes (`ProMedium` default, `ProDark`, `ProLightGray`, `ProLight`), 26 live tools, 9 menus, live previews | `4,859` LOC · 14-step exhaustive headless E2E test passed · 21 UI scenes rendered & visually inspected |

## Build & Run

### 1. Native Rune GPU Desktop UI
```bash
# Lean release build
cargo build --release --manifest-path rune-app/Cargo.toml
./rune-app/target/release/RattleCraft

# Build with Rune headless tooling (--snap / --tree / --scene)
cargo build --release --features tooling --manifest-path rune-app/Cargo.toml
./rune-app/target/release/RattleCraft --scene default --snap out/shots/default.png --scale 1

# Run exhaustive 14-step UI end-to-end test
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

# Inspect catalog (118 commands) or run batch pipelines
./rust-engine/target/release/rattlecraft-cli commands
./rust-engine/target/release/rattlecraft-cli info examples/sierra_dusk.rcraft

# Root-confined stdio JSON-RPC 2.0 MCP server (refuses startup without explicit roots)
./rust-engine/target/release/rattlecraft-cli mcp --headless \
  --automation-read-root /abs/path/in \
  --automation-write-root /abs/path/out

python3 tests/test_mcp.py
```

### 3. Standalone Zero-Libc Pure Rattle ELF (`bin/rattle-craft`)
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

- **26 Interactive Tools**: Move (`V`), Rect/Ellipse Marquee (`M`), Lasso (`L`), Magic Wand (`W`), Crop (`C` with Rule-of-Thirds & 8 handles), Eyedropper (`I`), Ruler (`I`), Brush (`B`), Pencil (`N`), Clone Stamp (`S`), Eraser (`E`), Magic Eraser (`E`), Blur (`R`), Sharpen (`R`), Smudge (`R`), Dodge (`O`), Burn (`O`), Sponge (`O`), Paint Bucket (`G`), Gradient (`G`), Pen (`P` with stroke/fill/select/clear), Shape (`U`), Type (`T`), Hand (`H`, 4-direction panning), Zoom (`Z`), plus Quick Mask (`Q`).
- **Compositing & Color**: 34 blend modes (`PassThrough` + 27 Photoshop + 6 Paint.NET), 7 layer kinds (`Raster`, `Group`, `Adjustment`, `Fill`, `Shape`, `Text`, plus Masks), 16 non-destructive adjustment kinds, live Drop Shadow / Outer Glow / Color Overlay FX, clipping masks, lock flags, and multi-document tabs.
- **9 Menus / 118 Commands**: File, Edit, Image, Layer, Type, Select, Filter (live preview dialogs for Gaussian/Motion/Radial Blur, Unsharp Mask, High Pass, Mosaic, Emboss, Find Edges, Noise, Twirl, Spherize, Pinch, Solarize, Median 3×3, Vignette, Clouds), View (rulers, grid, Quick Mask, zoom), Help, plus multi-word Command Palette (`⌘K`).
- **4 Authentic Photoshop 2026 Palettes**: `ProMedium` (default), `ProDark`, `ProLightGray`, `ProLight` — decoded to linear sRGB via IEC 61966-2-1 LUT for `rune::Color`.
- **10 File Formats**: `.rcraft` (`RCRF` v1), clean-room layered Adobe Photoshop `.psd` (`8BPS` v1 + PackBits RLE + `luni` Unicode names), PNG, JPEG, WebP, BMP, TGA, TIFF, QOI, PPM.
- **TrueType Typography**: Embedded SIL OFL `Inter` (Regular/Medium/SemiBold) and `JetBrains Mono` via `fontdue`.

## Examples

- `examples/sierra_dusk.rcraft` — 9-layer native showcase document (`.rcraft`)
- `examples/sierra_dusk.psd` — 9-layer Adobe Photoshop `8BPS` v1 export
- `examples/sierra_dusk.png` — Flattened PNG showcase output
- `examples/stage0_demo.png` — Output rendered by the standalone zero-libc Stage-0 Rattle ELF

## Honest Scope Notes

- Upstream `storytold/photocraft` spans ~1.5M lines of Rust across 24 crates (including niche subsystems such as video timeline, 3D rendering, RAW/IPP printing, plugin ABI, and disabled menu stubs). RattleCraft focuses on delivering the core interactive layered photo editor end-to-end without stubs or dead UI controls.
- The standalone Stage-0 ELF binary (`bin/rattle-craft`) is compiled with `--unproved` (`stage0.sh --unproved`); the 63 mathematical laws are proved separately in AnTT (`verification/`).
- The native `-O3` Rust engine and Rune GPU UI execute the transpiled pure Rattle core (`rust-engine/src/rt_core/`) together with clean safe-Rust extensions (`tools_ext.rs`, `psd.rs`, `codecs_io.rs`, `text_engine.rs`, `session.rs`, `mcp.rs`).
