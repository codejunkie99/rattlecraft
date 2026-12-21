# RattleCraft Architecture

RattleCraft is a full-fledged layered photo editor inspired by `storytold/photocraft`, authored with its pure core written in Anthropic's **Rattle** (`.rt`), core mathematical invariants proved in **AnTT** (`.antt`), layered codecs/MCP/CLI compiled at native `-O3` via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`), and a native GPU desktop UI built with **`anomalyco/rune`** (Rune by OpenCode).

## Layered Architecture (L0–L7)

```text
L7  rune-app/            Native GPU desktop UI (`anomalyco/rune`, #![forbid(unsafe_code)])
                         26 tools, 9 menus (118 commands), 4 Photoshop 2026 brightness palettes,
                         live previews, 34-mode blend picker, 16 adj editors, live FX, TrueType type,
                         vector shapes, Lasso/Pen/Ruler/Clone/Retouch, Quick Mask, rulers, grid,
                         histogram scope, layer filters, 4-dir pan, multi-doc tabs
L6  rust-engine/bin/     Native CLI (`rattlecraft-cli`: commands, demo, info, run, batch, mcp)
    rust-engine/src/mcp  Root-confined stdio JSON-RPC 2.0 MCP server (requires explicit R/W roots)
L5  crates/engine/       CommandOp, HistoryStack, apply_command (pure Rattle, #![total])
    rust-engine/session  StudioSession, 118 PhotoCraft-compatible CommandIds, Actions recorder,
                         rayon parallel checkerboard compositor
L4  rust-engine/text     Embedded SIL OFL TrueType type engine (`fontdue`: Inter + JetBrains Mono)
L3  crates/compose/      Document compositor: blend modes, fills, adjustments, shapes, masks, FX
    crates/format/       `.rcraft` (`RCRF` v1), PPM, BMP24, RFC 1950/1951 stored-block PNG
    rust-engine/psd      Clean-room layered Adobe Photoshop `8BPS` v1 reader/writer (PackBits RLE)
    rust-engine/codecs   Unified I/O across 10 formats (.rcraft, .psd, PNG, JPG, WebP, BMP, TGA, TIFF, QOI, PPM)
L2  crates/algo/         16 adjustments, separable O(W·H) box/Gaussian blur, unsharp mask, high pass,
                         mosaic, emboss, find edges, noise, twirl, vignette, clouds, histogram, selections
    crates/paint/        Brush, Pencil, Eraser, Dodge, Burn, Paint Bucket, 4 Gradient modes
    crates/vector/       Shape rasterizer: Rect, RoundedRect, Ellipse, Triangle, n-gon, 5-pt Star, Line
    rust-engine/tools_ext Extended interactive kernels: Lasso/Pen polygon mask/fill/stroke, Clone Stamp,
                         Blur/Sharpen/Smudge/Sponge retouch, Magic Eraser flood, selection expand/contract/feather,
                         Motion/Radial Blur, Spherize/Pinch, Solarize, Median 3×3, Auto Contrast/Color, Equalize
L1  crates/doc/          Document, Layer, 7 LayerKinds, 16 AdjustmentParams, FillSpec, ShapeStyle,
                         LayerEffects, LayerFlags, Guide
L0  crates/geom/         Fixed-point geometry, rect clamp, tiles, Bhaskara trig, cubic Bezier, resampling
    crates/color/        RGBA8/HSL/CMYK8, all 34 blend modes (PassThrough + 27 Photoshop + 6 Paint.NET)
    crates/raster/       Surface, Mask8, flips, 90/180/270° rotates, crop, resize, resample, opaque bounds
    crates/os/           Minimal Linux x86-64 syscalls (only crate permitted to touch `unsafe`)
```

## Single Source of Truth & Dual Compilation

1. **Pure Rattle Core (`crates/*.rt`, 4,691 LOC)**: authored with `#![total]`, zero libc, zero `std`/`String`. `crates/cli/src/main.rt` links against `crates/os` and compiles directly via the Stage-0 Rattle compiler (`stage0.sh --unproved`) to a standalone **984 KB** x86-64 ELF (`bin/rattle-craft`, `0` functions uncompiled, `0` NEEDED shared libraries / zero libc).
2. **AnTT Formal Proofs (`verification/src/*.antt`, 502 LOC)**: 63 machine-checked theorems across 6 pillars verified by `antt check` (88/88 admitted, 0 holes, 0 warnings) and `antt-core --kernel both` (`passed`, 1,388 kernel items, `axioms: none`).
3. **Mechanical 1:1 Transpilation (`tools/rattle_to_rust.py`)**: deterministically strips proof annotations, maps `#[derive(Drop)]` / `#[derive(Clone, Copy)]`, rewrites `alloc`/`core`/`crate::` module paths, and emits `rust-engine/src/rt_core/*.rs`. Both `rust-engine/` and `rune-app/` enforce `#![forbid(unsafe_code)]`.

## Security Model

- **Zero `unsafe` outside `crates/os`**: all image math, parsing, codecs, session management, MCP handling, and GPU UI run with `#![forbid(unsafe_code)]`.
- **Root-confined MCP Server**: `rattlecraft-cli mcp` refuses to start unless both `--automation-read-root <abs-dir>` and `--automation-write-root <abs-dir>` are passed explicitly; all filesystem paths are canonicalized and confined strictly inside those roots.
- **Bounded Buffers**: raster dimensions are clamped to `1..=16384`, with `16384 × 16384 × 4 < u32::MAX` formally proved in `Raster.antt`.

## Honest Architecture Notes

- `storytold/photocraft` spans ~1.5M lines of Rust across 24 crates (including niche subsystems such as video timeline, 3D, RAW/IPP, plugin ABI, and disabled menu stubs). RattleCraft delivers the interactive layered editor core end-to-end: L0–L7 design, 34 blend modes, 16 adjustment kinds, 26 live interactive tools, clean-room layered PSD + 9 flat codecs, TrueType typography, 118 command IDs, and root-confined MCP automation in a lean, verifiable codebase.
- The standalone Stage-0 ELF binary is compiled with `--unproved` (`rattle/reference/stage0/stage0.sh --unproved`) because full compiler-emitted machine-code proof discharge for large crates is separate from the standalone AnTT mathematical proofs.
- Interactive GPU rendering and native `-O3` performance are provided by executing the transpiled pure Rattle core (plus `tools_ext.rs` extended tool/filter kernels) inside `rust-engine/` and `rune-app/` (`anomalyco/rune`).
