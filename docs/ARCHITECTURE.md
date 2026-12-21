# RattleCraft Architecture

RattleCraft is a full-fledged layered photo editor inspired by `storytold/photocraft`, authored with its pure core written in Anthropic's **Rattle** (`.rt`), core mathematical invariants proved in **AnTT** (`.antt`), layered codecs/MCP/CLI compiled at native `-O3` via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`), and a native GPU desktop UI built with **`anomalyco/rune`** (Rune by OpenCode).

## Layered Architecture (L0–L7)

```text
L7  rune-app/            Native GPU desktop UI (`anomalyco/rune`, #![forbid(unsafe_code)])
                         35 tools, 10 inspector tabs, 9 menus (161 commands), 4 Photoshop 2026 palettes,
                         editable cubic Bézier Pen, Free Transform gizmo, inline canvas Type editing,
                         interactive Curves Spline modal, Print/PDF 1.4 modal, RAW/DNG modal,
                         layer drag-and-drop reorder, native `tx.open_file`, Quick Mask, rulers, grid
L6  rust-engine/bin/     Native CLI (`rattlecraft-cli`: commands, demo, info, run, batch, mcp)
    rust-engine/src/mcp  Root-confined stdio JSON-RPC 2.0 MCP server (requires explicit R/W roots)
L5  crates/engine/       CommandOp, HistoryStack, apply_command (pure Rattle, #![total])
    rust-engine/session  StudioSession, 161 PhotoCraft-compatible CommandIds, Actions recorder,
                         Variables/Data Sets, Smart Objects/Filters, Channels, Paths, rayon compositor
L4  rust-engine/text     Embedded SIL OFL TrueType type engine (`fontdue`: Inter + JetBrains Mono)
L3  crates/compose/      Document compositor: blend modes, fills, adjustments, shapes, masks, FX
    crates/format/       `.rcraft` (`RCRF` v1), PPM, BMP24, RFC 1950/1951 stored-block PNG
    rust-engine/psd      Clean-room layered Adobe Photoshop `8BPS` v1 reader/writer (PackBits RLE)
    rust-engine/codecs   Unified I/O across 10 formats (.rcraft, .psd, PNG, JPG, WebP, BMP, TGA, TIFF, QOI, PPM)
    rust-engine/formats_pro `.aco`/`.grd`/`.pat`/`.abr` preset loaders/writers, RGGB RAW/DNG demosaic,
                         valid PDF 1.4 Print export, safe deterministic Plugin ABI (5 built-in plugins)
L2  crates/algo/         16 adjustments, separable O(W·H) box/Gaussian blur, unsharp mask, high pass,
                         mosaic, emboss, find edges, noise, twirl, vignette, clouds, histogram, selections
    crates/paint/        Brush, Pencil, Eraser, Dodge, Burn, Paint Bucket, 4 Gradient modes
    crates/vector/       Shape rasterizer: Rect, RoundedRect, Ellipse, Triangle, n-gon, 5-pt Star, Line
    rust-engine/tools_ext Lasso/Pen polygon mask/fill/stroke, Clone Stamp, Blur/Sharpen/Smudge/Sponge,
                         Magic Eraser flood, selection modify, Motion/Radial Blur, Spherize/Pinch, Solarize, Median
    rust-engine/pro_tools Spot Healing, Healing Brush, Patch, Red Eye, Mixer Brush, Art History,
                         Color Replacement, Magnetic Lasso (Sobel snap), Brush Dynamics, Free Transform,
                         editable cubic Bézier `VectorPath`, monotone cubic Hermite Curves Spline LUT
    rust-engine/color_modes RGB/Gray/CMYK/CIE Lab D65/Indexed/Bitmap (Floyd-Steinberg), 8/16/32F HDR
                         (ACES/Reinhard tonemap), channel solo/visibility, Smart Objects & Filters, Variables
L1  crates/doc/          Document, Layer, 7 LayerKinds, 16 AdjustmentParams, FillSpec, ShapeStyle,
                         LayerEffects, LayerFlags, Guide
L0  crates/geom/         Fixed-point geometry, rect clamp, tiles, Bhaskara trig, cubic Bezier, resampling
    crates/color/        RGBA8/HSL/CMYK8, all 34 blend modes (PassThrough + 27 Photoshop + 6 Paint.NET)
    crates/raster/       Surface, Mask8, flips, 90/180/270° rotates, crop, resize, resample, opaque bounds
    crates/os/           Minimal Linux x86-64 syscalls (only crate permitted to touch `unsafe`)
```

## Single Source of Truth & Dual Compilation

1. **Pure Rattle Core (`crates/*.rt`, 4,691 LOC)**: authored with `#![total]`, zero libc, zero `std`/`String`. `crates/cli/src/main.rt` links against `crates/os` and compiles directly via the Stage-0 Rattle compiler (`stage0.sh --unproved`) to a standalone **984 KB** x86-64 Linux ELF (`bin/rattle-craft`, `0` functions uncompiled, `0` NEEDED shared libraries / zero libc).
2. **AnTT Formal Proofs (`verification/src/*.antt`, 502 LOC)**: 63 machine-checked theorems across 6 pillars verified by `antt check` (88/88 admitted, 0 holes, 0 warnings) and `antt-core --kernel both` (`passed`, 1,388 kernel items, `axioms: none`).
3. **Transpiled Core + Safe-Rust Pro Extensions (`rust-engine/`, `rune-app/`)**: `tools/rattle_to_rust.py` mechanically emits `rust-engine/src/rt_core/*.rs`. All engine/codec/pro extensions (`psd.rs`, `codecs_io.rs`, `text_engine.rs`, `tools_ext.rs`, `pro_tools.rs`, `color_modes.rs`, `formats_pro.rs`, `session.rs`, `mcp.rs`) and the Rune GPU UI enforce `#![forbid(unsafe_code)]`.

## Platform Compatibility (macOS / Linux / Windows)

- **macOS (Apple Silicon & Intel)**: `RattleCraft` (`rune-app/`) and `rattlecraft-cli` (`rust-engine/`) are **100% cross-platform safe Rust** and `anomalyco/rune` ships native `metal-backend` + `macos-standard-menus` enabled by default. Clone/build directly on macOS with `cargo build --release --manifest-path rune-app/Cargo.toml` (only change needed when outside this VM is pointing the `rune` / `rune-kit` path dependencies in `rune-app/Cargo.toml` at your local/git `anomalyco/rune` checkout).
- **Linux-only artifact**: only the standalone zero-libc Stage-0 binary `bin/rattle-craft` targets `#![targets("x86_64-linux")]` because `crates/os/src/lib.rt` emits direct Linux x86-64 syscalls.

## Security Model

- **Zero `unsafe` outside `crates/os`**: all image math, parsing, codecs, session management, safe deterministic plugin ABI (zero `dlopen`/arbitrary code), MCP handling, and GPU UI run with `#![forbid(unsafe_code)]`.
- **Root-confined MCP Server**: `rattlecraft-cli mcp` refuses to start unless both `--automation-read-root <abs-dir>` and `--automation-write-root <abs-dir>` are passed explicitly; all filesystem paths are canonicalized and confined strictly inside those roots.
- **Bounded Buffers**: raster dimensions are clamped to `1..=16384`, with `16384 × 16384 × 4 < u32::MAX` formally proved in `Raster.antt`.

## Honest Architecture Notes

- `storytold/photocraft` spans `5,280` `.rs` files / `1,455,861` LOC across 24 crates (including niche subsystems such as video timeline, 3D, IPP hardware printing, and arbitrary native plugin loading). RattleCraft delivers the full interactive layered photo editor workflow cleanly end-to-end with **161 live commands (0 missing)** and **35 interactive tools**.
- The standalone Stage-0 ELF binary is compiled with `--unproved` (`rattle/reference/stage0/stage0.sh --unproved`); the 63 mathematical invariants are proved separately in AnTT.
- Pure `.rt` covers the L0–L5 core (`4,691` LOC); advanced float/codec/UI/pro extensions (`pro_tools.rs`, `color_modes.rs`, `formats_pro.rs`, `psd.rs`, `codecs_io.rs`, `text_engine.rs`, `tools_ext.rs`, `session.rs`, `mcp.rs`, and `rune-app/`) are safe Rust (`#![forbid(unsafe_code)]`).
