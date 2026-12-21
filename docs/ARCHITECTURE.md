# RattleCraft Architecture

RattleCraft is a full-fledged layered photo editor inspired by `storytold/photocraft`, authored with its core engine written in Anthropic's **Rattle** (`.rt`), core mathematical invariants proved in **AnTT** (`.antt`), layered codecs/MCP/CLI compiled at native `-O3` via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`), and a native GPU desktop UI built with **`anomalyco/rune`** (Rune by OpenCode).

## Layered Architecture (L0–L7)

```text
L7  rune-app/            Native GPU desktop UI (`anomalyco/rune`, #![forbid(unsafe_code)])
                         35 tools, 10 inspector tabs, 9 menus (178 commands), 4 Photoshop 2026 palettes,
                         editable cubic Bézier Pen, Free Transform gizmo, inline canvas Type editing,
                         interactive Curves Spline modal, Print/PDF 1.4 modal, RAW/DNG modal,
                         Layer Style (fx) modal, Liquify Studio modal, Color Range modal, 2D HSV Color Picker,
                         Content-Aware Fill modal, Perspective Warp (8×8 DLT) modal, Puppet Warp modal,
                         Camera Raw Filter modal (12 controls + histogram), multi-stop Gradient Map Editor,
                         Selective Color 9-Range modal, upgraded Actions Studio Editor (JSON save/load),
                         Keyboard Shortcuts/Command Palette modal, cyan Guides & Snap, real contour Marching Ants,
                         Contextual Task Bar (incl. CA Fill), Before/After Split Compare wipe bar, Navigator Minimap
    rune-app/panels_fx   LayerStyle, Liquify, ColorRange, ColorPicker, Shortcuts, Navigator
    rune-app/panels_studio2 ContentAwareFill, PerspectiveWarp, PuppetWarp, CameraRaw, GradientMap, SelectiveColor
L6  rust-engine/bin/     Native CLI (`rattlecraft-cli`: commands, demo, info, run, batch, mcp)
    rust-engine/src/mcp  Root-confined stdio JSON-RPC 2.0 MCP server (requires explicit R/W roots)
L5  crates/engine/       CommandOp (incl. 14 pro ops), HistoryStack, apply_command (pure Rattle, #![total])
    rust-engine/session  StudioSession, 178 PhotoCraft-compatible CommandIds, Named Actions CRUD + JSON I/O,
                         Variables/Data Sets (+ batch `export_all_data_sets`), Smart Objects/Filters,
                         Channels, Paths, Guides/Snap, Liquify/Color Range/FX/Studio v2 dialog commands
L4  rust-engine/text     Embedded SIL OFL TrueType type engine (`fontdue`: Inter + JetBrains Mono)
L3  crates/compose/      Document compositor: blend modes, fills, adjustments, shapes, masks, FX
    crates/format/       `.rcraft` (`RCRF` v1), PPM, BMP24, RFC 1950/1951 stored-block PNG
    crates/psd/          Clean-room layered Adobe Photoshop `8BPS` v1 reader/writer (28 blend keys,
                         PackBits RLE, `0x03ED` DPI, Pascal + UTF-16BE `luni` names) [pure Rattle]
    crates/presets/      `.aco` v1+v2 codec, gradient renderer, 5 procedural patterns, `8BPT` `.pat` codec,
                         `RCRAW` 16-bit RGGB Bayer demosaic, PDF RGB-on-white flatten & fit layout,
                         5 safe deterministic plugin pixel kernels [pure Rattle]
    rust-engine/codecs   Unified I/O across 10 formats (.rcraft, .psd, PNG, JPG, WebP, BMP, TGA, TIFF, QOI, PPM)
    rust-engine/formats_pro Thin safe-Rust adapter over `rt_core::presets` + PDF 1.4/TIFF/DNG/.abr/.grd wrappers
L2  crates/algo/         16 adjustments, separable O(W·H) box/Gaussian blur, unsharp mask, high pass,
                         mosaic, emboss, find edges, noise, twirl, vignette, clouds, histogram, selections
    crates/paint/        Brush, Pencil, Eraser, Dodge, Burn, Paint Bucket, 4 Gradient modes
    crates/vector/       Shape rasterizer: Rect, RoundedRect, Ellipse, Triangle, n-gon, 5-pt Star, Line
    crates/retouch/      x16 scanline polygon fill/stroke, Clone Stamp, Blur/Sharpen/Smudge/Sponge brush,
                         Magic Eraser flood, selection Expand/Contract/Feather, Motion/Radial Blur,
                         Spherize/Pinch, Solarize, Median 3×3, Auto Contrast, Auto Color, Equalize [pure Rattle]
    crates/protools/     64-bit LCG Rng, BrushDynamicsFp, Spot Healing, Healing Brush, Patch Tool,
                         Red Eye, Mixer Brush, Art History, Color Replacement, Magnetic Lasso Sobel snap,
                         TransformParamsFp bilinear inverse map, BezierNodeFp cubic Bézier,
                         Fritsch-Carlson monotone cubic Hermite Curves LUT [pure Rattle]
    crates/colormode/    RGB/Gray/CMYK/CIE Lab D65 (17-knot sRGB IEC 61966-2-1)/Indexed/Bitmap
                         (Floyd-Steinberg), 8/16/32F HDR (ACES/Reinhard tonemap), channel views [pure Rattle]
    rust-engine/studio_fx Interactive Liquify warp engine (5 brush modes), Color Range fuzziness mask,
                         stride-aware contour segment extractor (Marching Ants), 2D HSV picker buffers,
                         Before/After split composite helper
    rust-engine/studio_pro2 Content-Aware Fill (diffusion/exemplar/color-adapt), exact 8×8 DLT Perspective
                         homography warp, multi-pin RBF Puppet Warp, 12-param Camera Raw Filter, multi-stop
                         Gradient Map LUT, 9-range Selective Color, Shadows/Highlights, Tilt-Shift blur,
                         Chromatic Aberration, 45° Halftone Screen
    rust-engine/tools_ext, pro_tools, color_modes, psd
                         Thin safe-Rust adapters delegating core pixel math/codecs to `rt_core::*`
L1  crates/doc/          Document, Layer, 7 LayerKinds, 16 AdjustmentParams, FillSpec, ShapeStyle,
                         LayerEffects, LayerFlags, Guide
L0  crates/geom/         Fixed-point geometry, rect clamp, tiles, Bhaskara trig, cubic Bezier, resampling
    crates/color/        RGBA8/HSL/CMYK8, all 34 blend modes (PassThrough + 27 Photoshop + 6 Paint.NET)
    crates/raster/       Surface, Mask8, flips, 90/180/270° rotates, crop, resize, resample, opaque bounds
    crates/os/           Minimal Linux x86-64 syscalls (only crate permitted to touch `unsafe`)
```

## Single Source of Truth & Dual Compilation

1. **Pure Rattle Core (`crates/**/*.rt`, `8,834` LOC across `17` crates)**: authored with `#![total]`, zero libc, zero `std`/`String`/floats (integer fixed-point throughout). `crates/cli/src/main.rt` (v`0.2.0`) links against `crates/os` and compiles directly via the Stage-0 Rattle compiler (`stage0.sh --unproved`) to a standalone **`1.7 MB`** x86-64 Linux ELF (`bin/rattle-craft`, `0` functions uncompiled, `0` NEEDED shared libraries / zero libc).
2. **AnTT Formal Proofs (`verification/src/*.antt`, `618` LOC across `9` modules)**: **`80` machine-checked theorems across 7 pillars** (including `ProParity.antt`) verified by `antt check` (`107/107` admitted, `0` rejected, `0` holes, `0` warnings) and `antt-core --kernel both --allow-native-ext nat` (`passed`, `1,426` kernel items, `170` native `nat` answers, `axioms: none`).
3. **Transpiled Core + Safe-Rust Pro Extensions (`rust-engine/`, `rune-app/`)**: `tools/rattle_to_rust.py` mechanically emits `rust-engine/src/rt_core/*.rs` (`8,358` LOC generated, `16` files). Hand-written safe Rust engine adapters + `studio_fx.rs` + `studio_pro2.rs` + `session.rs` + `mcp.rs` total `6,065` LOC (`13` files), and the Rune GPU UI totals `9,026` LOC (`8` files) — **59.3%** of the engine (`8,834 / 14,899`) and **36.9%** of the full app (`8,834 / 23,925`) are pure Rattle (`.rt`).

## Platform Compatibility (macOS / Linux / Windows)

- **macOS (Apple Silicon & Intel)**: `RattleCraft` (`rune-app/`) and `rattlecraft-cli` (`rust-engine/`) are **100% cross-platform safe Rust** and `anomalyco/rune` ships native `metal-backend` + `macos-standard-menus` enabled by default. Clone/build directly on macOS with `cargo build --release --manifest-path rune-app/Cargo.toml` (only change needed when outside this VM is pointing the `rune` / `rune-kit` path dependencies in `rune-app/Cargo.toml` at your local/git `anomalyco/rune` checkout).
- **Linux-only artifact**: only the standalone zero-libc Stage-0 binary `bin/rattle-craft` targets `#![targets("x86_64-linux")]` because `crates/os/src/lib.rt` emits direct Linux x86-64 syscalls.

## Security Model

- **Zero `unsafe` outside `crates/os`**: all image math, parsing, codecs, session management, safe deterministic plugin ABI (zero `dlopen`/arbitrary code), MCP handling, and GPU UI run with `#![forbid(unsafe_code)]`.
- **Root-confined MCP Server**: `rattlecraft-cli mcp` refuses to start unless both `--automation-read-root <abs-dir>` and `--automation-write-root <abs-dir>` are passed explicitly; all filesystem paths are canonicalized and confined strictly inside those roots.
- **Bounded Buffers**: raster dimensions are clamped to `1..=16384`, with `16384 × 16384 × 4 < u32::MAX` formally proved in `Raster.antt`.

## Honest Architecture Notes

- `storytold/photocraft` spans `5,280` `.rs` files / `1,455,861` LOC across 24 crates (including niche subsystems such as video timeline, 3D, IPP hardware printing, and arbitrary native plugin loading). RattleCraft delivers the full interactive layered photo editor workflow cleanly end-to-end with **178 live commands (0 missing)** and **35 interactive tools**.
- The standalone Stage-0 ELF binary is compiled with `--unproved` (`rattle/reference/stage0/stage0.sh --unproved`); the 80 mathematical invariants are proved separately in AnTT.
- Pure `.rt` covers the L0–L5 core plus retouch, pro tools, color modes, PSD, and presets (`8,834` LOC); interactive studio FX (`studio_fx.rs`, `studio_pro2.rs`), thin Rust/codec/font/session/MCP adapters (`6,065` LOC total hand Rust engine), and the Rune GPU UI (`9,026` LOC) are safe Rust (`#![forbid(unsafe_code)]`).
