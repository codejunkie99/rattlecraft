# Attribution & Provenance

RattleCraft is a clean-room layered photo editor authored in Anthropic's **Rattle** (`.rt`)
with machine-checked **AnTT** formal proofs (`.antt`) and a native GPU UI built on **Rune**
(`anomalyco/rune`, Rune by OpenCode).

## Specifications & Mathematical Standards
- **Blend Modes**: Public W3C Compositing and Blending Level 1/2 & ISO 32000-2 (PDF) specifications.
- **PSD File Format**: Public Adobe Photoshop File Formats Specification (`8BPS` v1, PackBits RLE).
- **PNG / zlib / DEFLATE**: RFC 1950, RFC 1951, and ISO/IEC 15948.
- **Luminance**: ITU-R BT.601 integer coefficients (`77R + 150G + 29B`).

## Fonts & Licenses
All embedded fonts live in `assets/fonts/` under the **SIL Open Font License 1.1**:
- `Inter-Regular.ttf`, `Inter-Medium.ttf`, `Inter-SemiBold.ttf` — see `assets/fonts/OFL-Inter.txt`.
- `JetBrainsMono-Regular.ttf` — see `assets/fonts/OFL-JetBrainsMono.txt`.

## Icons
- Inline stroke SVG UI icons in `rune-app/src/theme.rs` follow standard 24×24 geometric iconography (ISC/MIT Lucide style).
- Reference icons in `assets/icons/` include original license notices (`LICENSE-lucide.txt`, `LICENSE-symmetry-axes.txt`, `LICENSE-noun-magnetic-lasso.txt`).

## Upstream Frameworks
- **Rattle & AnTT**: `anthropics/rattle` (Apache-2.0)
- **Rune**: `anomalyco/rune` (Rune by OpenCode)
- **Feature Inspiration**: Command IDs and layered workflow inspired by `storytold/photocraft` (Apache-2.0 / MIT).
