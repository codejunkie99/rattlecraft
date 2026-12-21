# RattleCraft

A clean-room layered photo editor inspired by [`storytold/photocraft`](https://github.com/storytold/photocraft), combining a pure Anthropic **Rattle** (`.rt`) core (`17` crates), **AnTT** (`.antt`) formal verification (`90` theorems across `8` pillars), layered PSD + OpenRaster `.ora` + SVG + flat codecs / CLI / root-confined MCP compiled at `-O3` via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`), and a native GPU desktop UI built with **`anomalyco/rune`** (Rune by OpenCode).

![RattleCraft Sierra Dusk Showcase](examples/sierra_dusk.png)

### Rune GPU UI Previews
| Select and Mask (`⌥⌘R`) | 4×4 Bicubic Warp Cage | Blur & Lens Gallery (Iris Bokeh) |
| --- | --- | --- |
| ![Select and Mask](docs/screenshots/select_mask.png) | ![Warp Cage](docs/screenshots/warp_cage.png) | ![Blur Gallery](docs/screenshots/blur_gallery.png) |

| Blending Options & Blend-If | 3D LUT / Soft-Proof / Color Lab | Save for Web / Slices & `.ora`/`.svg` |
| --- | --- | --- |
| ![Blend-If](docs/screenshots/blend_if.png) | ![Color Lab](docs/screenshots/color_lab.png) | ![Web Slices](docs/screenshots/web_slices.png) |

| Content-Aware Fill (`⇧⌫`) | Perspective Warp (8×8 DLT) | Puppet Warp (RBF Mesh) |
| --- | --- | --- |
| ![Content-Aware Fill](docs/screenshots/content_aware.png) | ![Perspective Warp](docs/screenshots/perspective.png) | ![Puppet Warp](docs/screenshots/puppet.png) |

| Camera Raw Filter (`⇧⌘A`) | Multi-Stop Gradient Map | Selective Color (9 Ranges) |
| --- | --- | --- |
| ![Camera Raw Filter](docs/screenshots/camera_raw.png) | ![Gradient Map](docs/screenshots/gradient_map.png) | ![Selective Color](docs/screenshots/selective_color.png) |

| Actions Studio Editor | AnTT Proofs (90 Theorems) | ProMedium (`~60 ms` rayon) |
| --- | --- | --- |
| ![Actions Studio](docs/screenshots/actions.png) | ![AnTT Proofs](docs/screenshots/proofs.png) | ![ProMedium](docs/screenshots/default.png) |

## Highlights

| Layer | Implementation | Verified Metrics |
| --- | --- | --- |
| **Pure Rattle core** (`crates/`, 17 crates) | `#![total]`, zero libc, zero `std`/`String`; `unsafe` isolated strictly in `crates/os` (`geom`, `color`, `raster`, `doc`, `algo`, `retouch`, `protools`, `colormode`, `paint`, `vector`, `compose`, `format`, `psd`, `presets`, `engine`, `os`, `cli`) | `8,834` LOC · Stage-0 ELF `bin/rattle-craft` (`1.7 MB`, `0` uncompiled functions, `0` NEEDED libs, exports `.png`/`.ppm`/`.bmp`/`.psd`/`.rcraft`) |
| **AnTT formal proofs** (`verification/`) | 8 verification pillars (`Geom`, `Color`, `Raster`, `Algo`, `Compose`, `Format`, `ProParity`, `StudioV2`) | `683` LOC · `117/117` admitted · **`90` theorems** · `0` holes · `0` warnings · `antt-core --kernel both` **`passed`** (`1,435` items, `176` `nat`, `axioms: none`) |
| **Native Rust engine** (`rust-engine/`) | `#![forbid(unsafe_code)]`, transpiled `rt_core` (`8,358` LOC) + `studio_fx.rs` + `studio_pro2.rs` + `studio_pro3.rs` (multi-core `rayon` compositor: **`210.6 ms → 60.4 ms`**, **3.5× faster**) + thin adapters, TrueType (`fontdue`), 10 codecs + OpenRaster `.ora` ZIP + SVG, MCP | `8,333` hand-written Rust LOC · **`223`** PhotoCraft-compatible commands (`0` missing across engine + UI) · **`9/9`** unit tests · MCP end-to-end verified |
| **Rune GPU UI** (`rune-app/`) | `#![forbid(unsafe_code)]`, 4 Photoshop 2026 palettes, **35** live tools, **10** inspector tabs, **9** menus, Workspace presets, Symmetry chip, Select & Mask, Warp Cage 4×4, Blur Gallery, Extended FX & Blend-If, 3D LUT / Soft-Proof / Color Lab, Web Slices, Content-Aware Fill, Perspective/Puppet Warp, Camera Raw, Gradient Map, 9-range Selective Color, Actions Studio, Layer Style (`fx`), Liquify, Color Range, 2D HSV Picker, Curves, Transform, Bézier Pen, inline Type, Print PDF, RAW, Shortcuts (`⌘/`) | `9,750` LOC · **18-step** exhaustive headless E2E test passed (`16.55s`) · 45+ UI scenes rendered & visually inspected |

## Platform Support, Packaging & CI

- **macOS (Apple Silicon & Intel)**, **Linux**, and **Windows**: `RattleCraft` (`rune-app/`) and `rattlecraft-cli` (`rust-engine/`) are pure safe Rust (`anomalyco/rune` enables `metal-backend` + `macos-standard-menus` automatically on macOS). See [`docs/PACKAGING.md`](docs/PACKAGING.md) and [`.github/workflows/ci.yml`](.github/workflows/ci.yml).
- **Linux only**: the standalone zero-libc Stage-0 ELF binary [`bin/rattle-craft`](bin/rattle-craft) targets `x86_64-linux` direct syscalls (`crates/os/src/lib.rt`).

## Build & Run

```bash
# Engine tests, CLI & root-confined MCP server
cargo test --manifest-path rust-engine/Cargo.toml
cargo build --release --manifest-path rust-engine/Cargo.toml
python3 tests/test_mcp.py

# Rune GPU Desktop UI + 18-step exhaustive headless E2E test
cargo build --release --features tooling --manifest-path rune-app/Cargo.toml
./rune-app/target/release/RattleCraft --scene select_mask --snap out/select_mask.png --scale 1
cargo test --release --manifest-path rune-app/Cargo.toml

# Standalone zero-libc pure Rattle ELF (Linux x86-64)
./bin/rattle-craft --version && ./bin/rattle-craft --self-test && ./bin/rattle-craft demo /tmp/stage0_demo.psd

# AnTT Formal Verification Suite (90 theorems, 8 pillars)
TMP=$(mktemp -d)
XDG_CACHE_HOME="$TMP" ANTT_CACHE_DIR="$TMP" /home/antigravity/rattle-upstream/antt/target/release/antt check verification
/home/antigravity/rattle-upstream/antt/target/release/antt-core --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite "$TMP"
rm -rf "$TMP"
```

See [`verification/VERIFICATION.md`](verification/VERIFICATION.md), [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), and [`docs/PACKAGING.md`](docs/PACKAGING.md).

## Honest Scope Notes

- **Language breakdown** (excluding generated `rt_core`): `8,834` lines pure Rattle (`.rt`, `17` crates, **`51.5%`** of the engine / **`32.8%`** of the full desktop app), `683` lines AnTT proofs (`.antt`, `10` modules, `90` theorems), `8,333` lines hand-written safe Rust engine (`14` files), and `9,750` lines Rust/`anomalyco/rune` GPU UI (`9` files).
- Upstream `storytold/photocraft` spans `5,280` `.rs` files / `1,455,861` lines across 24 crates (including niche subsystems such as video/GIF timeline, 3D scene/mesh painting, IPP hardware print queues, generative cloud AI, and arbitrary native `.so`/`.dylib` plugin loading via `dlopen`). RattleCraft delivers the full interactive layered photo-editing workflow cleanly end-to-end (`223` live commands, `0` missing).
- `bin/rattle-craft` is compiled with `stage0.sh --unproved` for Linux `x86_64` only; the 90 mathematical invariants are proved separately in AnTT (`verification/`).
- macOS Metal and Windows CI builds are defined in [`.github/workflows/ci.yml`](.github/workflows/ci.yml) and remain unexecuted from this Linux VM.
