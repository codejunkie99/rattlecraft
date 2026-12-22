# Sources and licenses

The packages in this repository have the license Apache-2.0. This page names the work of others.

## Specifications

The code follows public specifications and textbooks:

- Blend modes: W3C Compositing and Blending Level 1, and ISO 32000 (PDF).
- PSD and PSB files: Adobe Photoshop File Formats Specification.
- PNG, zlib and DEFLATE: ISO/IEC 15948, RFC 1950 and RFC 1951.
- Color profiles: ICC.1. Luminance in the core: ITU-R BT.601 with whole numbers
  (`77R + 150G + 29B`).
- Type: the OpenType specification and the Unicode Character Database.
- MCP: the protocol versions 2024-11-05, 2025-03-26 and 2025-06-18, and JSON-RPC 2.0.

The pages in [`docs/studio5/`](docs/studio5/README.md) name more sources for single functions.

## Fonts

The files in `assets/fonts/` have the SIL Open Font License 1.1:

- `Inter-Regular.ttf`, `Inter-Medium.ttf`, `Inter-SemiBold.ttf`: see `assets/fonts/OFL-Inter.txt`.
- `JetBrainsMono-Regular.ttf`: see `assets/fonts/OFL-JetBrainsMono.txt`.

## Icons

The icons in `assets/icons/` have their licenses in the same folder: `LICENSE-lucide.txt`,
`LICENSE-symmetry-axes.txt` and `LICENSE-noun-magnetic-lasso.txt`. `rune-app/src/theme.rs` has stroke
icons in the style of Lucide (licenses ISC and MIT).

## Neural network

The program in `tools/train_models/` made the model for super resolution,
`rust-engine/assets/models/superres2x.rcmodel`. The training used
generated pictures, text in the fonts above, and a part of `examples/sierra_dusk.png`. See
[`docs/studio5/neural.md`](docs/studio5/neural.md).

## Rust crates

The engine uses `image`, `fontdue`, `ttf-parser`, `serde`, `serde_json`, `rayon` and `flate2`.
`rust-engine/Cargo.lock` has the versions of these crates and of their dependencies. Each crate has
its own license.

## Other projects

- **Rattle and AnTT** (`anthropics/rattle`): the language of `crates/` and the proof language of
  `verification/`. This repository does not contain their source code.
- **Rune** (`anomalyco/rune`, license MIT): the framework for the window. This repository does not
  contain its source code. `tools/ui-harness/rune` and `tools/ui-harness/rune-kit` are test doubles. They were
  written from the way `rune-app/src` uses the framework.
- **PhotoCraft** (`storytold/photocraft`): the model for the feature list and the command names. Its
  source code was not available for the work on version 5.
