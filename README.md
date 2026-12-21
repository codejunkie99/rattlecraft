# RattleCraft

A clean-room layered photo editor inspired by [`storytold/photocraft`](https://github.com/storytold/photocraft), combining a pure Anthropic **Rattle** (`.rt`) core (`17` crates), **AnTT** (`.antt`) formal verification (`100` theorems across `9` pillars), layered PSD + OpenRaster `.ora` + animated GIF89a + SVG + flat codecs / CLI / root-confined MCP compiled at `-O3` via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`), and a native GPU desktop UI built with **`anomalyco/rune`** (Rune by OpenCode).

![RattleCraft Sierra Dusk Showcase](examples/sierra_dusk.png)

### Rune GPU UI Previews
| Video / GIF Timeline (GIF89a) | 3D Scene & Mesh Studio (Phong) | AI / Compute Studio (Local) |
| --- | --- | --- |
| ![Timeline](docs/screenshots/timeline.png) | ![3D Studio](docs/screenshots/studio_3d.png) | ![AI Studio](docs/screenshots/ai_studio.png) |

| Sandboxed Shader Plugin VM | Print Queue / PDF Spooler | Radial-8 Symmetry Guides |
| --- | --- | --- |
| ![Shader VM](docs/screenshots/shader_lab.png) | ![Print Queue](docs/screenshots/print_queue.png) | ![Symmetry Painting](docs/screenshots/sym_paint.png) |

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

| Actions Studio Editor | AnTT Proofs (100 Theorems) | ProMedium (`~60 ms` rayon) |
| --- | --- | --- |
| ![Actions Studio](docs/screenshots/actions.png) | ![AnTT Proofs](docs/screenshots/proofs.png) | ![ProMedium](docs/screenshots/default.png) |

## Highlights

| Layer | Implementation | Verified Metrics |
| --- | --- | --- |
| **Pure Rattle core** (`crates/`, 17 crates) | `#![total]`, zero libc, zero `std`/`String`; `unsafe` isolated strictly in `crates/os` (`geom`, `color`, `raster`, `doc`, `algo`, `retouch`, `protools`, `colormode`, `paint`, `vector`, `compose`, `format`, `psd`, `presets`, `engine`, `os`, `cli`) | `8,834` LOC · Stage-0 ELF `bin/rattle-craft` (`1.7 MB`, `0` uncompiled functions, `0` NEEDED libs, exports `.png`/`.ppm`/`.bmp`/`.psd`/`.rcraft`) |
| **AnTT formal proofs** (`verification/`) | 9 verification pillars (`Geom`, `Color`, `Raster`, `Algo`, `Compose`, `Format`, `ProParity`, `StudioV2`, `StudioV3`) | `740` LOC · `127/127` admitted · **`100` theorems** · `0` holes · `0` warnings · `antt-core --kernel both` **`passed`** (`1,444` items, `182` `nat`, `axioms: none`) |
| **Native Rust engine** (`rust-engine/`) | `#![forbid(unsafe_code)]`, transpiled `rt_core` (`8,358` LOC) + `studio_fx.rs` + `studio_pro2.rs` + `studio_pro3.rs` + `studio_pro4.rs` (multi-core `rayon` compositor, Timeline/GIF89a, 3D Z-buffer Phong rasterizer, local AI/compute tools, safe sandboxed Shader VM, PDF Print Queue, stylus pressure curve, OpenRaster `.ora` ZIP + SVG, MCP) | `9,367` hand-written Rust LOC · **`240`** PhotoCraft-compatible commands (`0` missing across engine + UI) · **`10/10`** unit tests · MCP end-to-end verified |
| **Rune GPU UI** (`rune-app/`) | `#![forbid(unsafe_code)]`, 4 Photoshop 2026 palettes, **36** live tools (incl. `QuickSelect`), **10** inspector tabs, **9** menus, Workspace presets, live Symmetry mirror brush + axis overlay, velocity-sensitive Stylus Pressure (`Pen`), timed crash-recovery Autosave, Timeline/GIF, 3D Studio, AI Studio, Shader VM Lab, Print Queue, Select & Mask, Warp Cage 4×4, Blur Gallery, Extended FX & Blend-If, 3D LUT / Soft-Proof / Color Lab, Web Slices, Content-Aware Fill, Perspective/Puppet Warp, Camera Raw, Gradient Map, 9-range Selective Color, Actions Studio, Layer Style (`fx`), Liquify, Color Range, 2D HSV Picker, Curves, Transform, Bézier Pen, inline Type, Print PDF, RAW, Shortcuts (`⌘/`) | `10,647` LOC · **19-step** exhaustive headless E2E test passed · 50+ UI scenes rendered & visually inspected |

## Platform Support, Packaging & CI

- **macOS (Apple Silicon & Intel)**, **Linux**, and **Windows**: `RattleCraft` (`rune-app/`) and `rattlecraft-cli` (`rust-engine/`) are pure safe Rust (`anomalyco/rune` enables `metal-backend` + `macos-standard-menus` automatically on macOS). See [`docs/PACKAGING.md`](docs/PACKAGING.md) and [`.github/workflows/ci.yml`](.github/workflows/ci.yml).
- **Linux only**: the standalone zero-libc Stage-0 ELF binary [`bin/rattle-craft`](bin/rattle-craft) targets `x86_64-linux` direct syscalls (`crates/os/src/lib.rt`).

## Build & Run

```bash
# Engine tests, CLI & root-confined MCP server
cargo test --manifest-path rust-engine/Cargo.toml
cargo build --release --manifest-path rust-engine/Cargo.toml
python3 tests/test_mcp.py

# Rune GPU Desktop UI + 19-step exhaustive headless E2E test
cargo build --release --features tooling --manifest-path rune-app/Cargo.toml
./rune-app/target/release/RattleCraft --scene studio_3d --snap out/studio_3d.png --scale 1
cargo test --release --manifest-path rune-app/Cargo.toml

# Standalone zero-libc pure Rattle ELF (Linux x86-64)
./bin/rattle-craft --version && ./bin/rattle-craft --self-test && ./bin/rattle-craft demo /tmp/stage0_demo.psd

# AnTT Formal Verification Suite (100 theorems, 9 pillars)
TMP=$(mktemp -d)
XDG_CACHE_HOME="$TMP" ANTT_CACHE_DIR="$TMP" /home/antigravity/rattle-upstream/antt/target/release/antt check verification
/home/antigravity/rattle-upstream/antt/target/release/antt-core --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite "$TMP"
rm -rf "$TMP"
```

See [`verification/VERIFICATION.md`](verification/VERIFICATION.md), [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), and [`docs/PACKAGING.md`](docs/PACKAGING.md).

## Honest Scope Notes

- **Language breakdown** (excluding generated `rt_core`): `8,834` lines pure Rattle (`.rt`, `17` crates, **`48.5%`** of the engine / **`30.6%`** of the full desktop app), `740` lines AnTT proofs (`.antt`, `11` modules, `100` theorems), `9,367` lines hand-written safe Rust engine (`15` files), and `10,647` lines Rust/`anomalyco/rune` GPU UI (`10` files).
- **Local/safe implementations of heavy subsystems**: AI tools run deterministic local on-device algorithms (no cloud diffusion API keys or multi-GB weights); Shader Plugins execute inside a pure safe-Rust expression AST VM (no unsafe native `.so`/`.dylib` `dlopen`); Print Queue spools real PDF 1.4 jobs to disk (ready for system `lp`/IPP).
- `bin/rattle-craft` is compiled with `stage0.sh --unproved` for Linux `x86_64` only; the 100 mathematical invariants are proved separately in AnTT (`verification/`).
- macOS Metal and Windows CI builds are defined in [`.github/workflows/ci.yml`](.github/workflows/ci.yml) and remain unexecuted from this Linux VM.
