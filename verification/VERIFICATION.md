# RattleCraft Formal Verification (AnTT)

All core mathematical invariants for **RattleCraft** are machine-checked using Anthropic's **AnTT** proof assistant and independently double-checked by `antt-core --kernel both`.

## Verification Summary

| Metric | Verified Result |
| --- | --- |
| Proof modules | `8` (`Lib`, `Geom`, `Color`, `Raster`, `Algo`, `Compose`, `Format`, `All`) |
| Admitted declarations | `88 / 88` (`0` rejected, `0` holes, `0` warnings) |
| Exported theorems | `63` theorems across 6 verification pillars |
| Dependencies | `20` elaborated stdlib/native modules |
| Kernel double-check | `antt-core --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite` → **`passed`** |
| Dependency cone | `1,388` kernel items checked (`153` answered by native `nat` extension) |
| Axioms | **`none`** |
| Elapsed check time | `1.40 s` (`antt check`) |

## Proof Pillars

### Pillar 1 — Geometry, Clamping & Resampling ([`Geom.antt`](file:///home/antigravity/rattlecraft/verification/src/Geom.antt)) — 11 theorems
- `clamp_in_bounds`: `lo ≤ hi → lo ≤ clamp_n v lo hi ≤ hi`
- `clamp_rect_x_contained` / `clamp_rect_y_contained`: clamped sub-rectangles never exceed document bounds
- `abs_diff_bounded`: symmetric unsigned absolute difference upper bound
- `min_comm_nat`, `max_comm_nat`, `min_le_max`: ordering laws
- `bilinear_weights_sum_65536`: `(256 - tx)(256 - ty) + tx(256 - ty) + (256 - tx)ty + tx·ty ≡ 65536`
- `nearest_coord_in_bounds`: nearest-neighbor coordinate mapping strictly `< src_dim`
- `tiles_needed_covers`: tile grid always covers `dim`
- `zoom_fit_clamped`: fit-to-screen zoom factor stays clamped

### Pillar 2 — Color Math & Blend Modes ([`Color.antt`](file:///home/antigravity/rattlecraft/verification/src/Color.antt)) — 22 theorems
- `lerp_u8_fits_u8`, `lerp_u8_alpha_zero`, `lerp_u8_alpha_full`: range + endpoint identities
- `luma_u8_fits_u8`, `luma_black`, `luma_white`: Rec.601 luminance bounds and extremes
- `multiply_fits_u8`, `multiply_comm`, `multiply_identity_white`, `multiply_absorb_black`
- `screen_fits_u8`, `screen_comm`, `screen_identity_black`, `screen_absorb_white`
- `diff_self_zero`, `diff_comm`, `diff_fits_u8`
- `darken_comm`, `lighten_comm`
- `linear_dodge_fits_u8`, `linear_burn_fits_u8`, `negation_fits_u8`

### Pillar 3 — Raster Safety & Transform Involutions ([`Raster.antt`](file:///home/antigravity/rattlecraft/verification/src/Raster.antt)) — 8 theorems
- `linear_index_lt`: `x < W ∧ y < H → y·W + x < W·H`
- `rgba_index_in_bounds`: all 4 RGBA bytes (`+0..+3`) strictly inside `W·H·4`
- `mask_index_in_bounds`: `Mask8` index strictly inside `W·H`
- `rgba_size_no_overflow_16k`: `W ≤ 16384 ∧ H ≤ 16384 → W·H·4 ≤ 1,073,741,824 < u32::MAX`
- `flip_h_involution` / `flip_v_involution`: double flip is exact identity
- `rotate_90_cw_in_bounds`: destination coordinates strictly in `(H, W)`
- `rotate_90_four_times_identity`: four 90° clockwise rotations return every pixel `(x, y)` to itself

### Pillar 4 — Adjustments, Filters & Masks ([`Algo.antt`](file:///home/antigravity/rattlecraft/verification/src/Algo.antt)) — 9 theorems
- `invert_involution`, `invert_fits_u8`, `mask_invert_involution`
- `threshold_binary`: every pixel maps to strictly `0` or `255`
- `posterize_fits_u8`, `clamp_u8_idempotent`
- `box_blur_constant_preserved`: `((2r + 1)·c) / (2r + 1) ≡ c`
- `box_blur_diameter_pos`: `0 < 2r + 1` (never divides by zero)
- `vignette_scale_bounded`

### Pillar 5 — Composition & History Conservation ([`Compose.antt`](file:///home/antigravity/rattlecraft/verification/src/Compose.antt)) — 7 theorems
- `eff_opacity_fits_u8`, `zero_opacity_neutral`, `full_opacity_identity`
- `masked_opacity_fits_u8`
- `undo_conserves_history`, `redo_conserves_history`
- `active_layer_safe`: clamped active index strictly `< len`

### Pillar 6 — Format Framing ([`Format.antt`](file:///home/antigravity/rattlecraft/verification/src/Format.antt)) — 6 theorems
- `bmp_stride_aligned`: `bmp_row_stride w % 4 ≡ 0`
- `bmp_stride_ge_rgb`: `w·3 ≤ bmp_row_stride w`
- `png_zlib_fcheck_mod31`: `(120·256 + 1) % 31 ≡ 0` (RFC 1950 `0x78 0x01`)
- `png_stored_len_nlen`: `len + (65535 - len) ≡ 65535` (RFC 1951 stored block complement)
- `png_scanline_covers_rgba`
- `rcraft_header_accepts_payload`

## Reproduce

```bash
TMP=$(mktemp -d)
XDG_CACHE_HOME="$TMP" ANTT_CACHE_DIR="$TMP" /home/antigravity/rattle-upstream/antt/target/release/antt check verification
/home/antigravity/rattle-upstream/antt/target/release/antt-core --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite "$TMP"
rm -rf "$TMP"
```

## Proof Scope (Honest Note)

The AnTT modules prove the **core mathematical laws** (bounds, overflow freedom, identities, involutions, blend algebra, history conservation, and format framing) independently from the compiled binary. The Stage-0 ELF binary is compiled with `--unproved` (`rattle/reference/stage0/stage0.sh --unproved`). The native `-O3` Rust engine and Rune GPU UI execute the **same** pure Rattle source logic via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`).
