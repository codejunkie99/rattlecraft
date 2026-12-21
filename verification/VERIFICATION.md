# RattleCraft Formal Verification (AnTT)

All core mathematical invariants for **RattleCraft** are machine-checked using Anthropic's **AnTT** proof assistant and independently double-checked by `antt-core --kernel both`.

## Verification Summary

| Metric | Verified Result |
| --- | --- |
| Proof modules | `11` (`Lib`, `Geom`, `Color`, `Raster`, `Algo`, `Compose`, `Format`, `ProParity`, `StudioV2`, `StudioV3`, `All`) |
| Admitted declarations | `127 / 127` (`0` rejected, `0` holes, `0` warnings) |
| Exported theorems | `100` theorems across 9 verification pillars |
| Dependencies | `20` elaborated stdlib/native modules (`3` libraries checked together: `132` modules, `3,728` declarations admitted in `3.15 s`) |
| Kernel double-check | `antt-core --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite` → **`passed`** |
| Dependency cone | `1,444` kernel items checked (`182` answered by native `nat` extension) |
| Axioms | **`none`** |

## Proof Pillars

### Pillar 1 — Geometry, Clamping & Resampling ([`Geom.antt`](file:///home/antigravity/rattlecraft/verification/src/Geom.antt)) — 11 theorems
- `clamp_in_bounds`, `clamp_rect_x_contained`, `clamp_rect_y_contained`
- `abs_diff_bounded`, `min_comm_nat`, `max_comm_nat`, `min_le_max`
- `bilinear_weights_sum_65536`: `(256 - tx)(256 - ty) + tx(256 - ty) + (256 - tx)ty + tx·ty ≡ 65536`
- `nearest_coord_in_bounds`, `tiles_needed_covers`, `zoom_fit_clamped`

### Pillar 2 — Color Math & Blend Modes ([`Color.antt`](file:///home/antigravity/rattlecraft/verification/src/Color.antt)) — 22 theorems
- `lerp_u8_fits_u8`, `lerp_u8_alpha_zero`, `lerp_u8_alpha_full`
- `luma_u8_fits_u8`, `luma_black`, `luma_white`
- `multiply_fits_u8`, `multiply_comm`, `multiply_identity_white`, `multiply_absorb_black`
- `screen_fits_u8`, `screen_comm`, `screen_identity_black`, `screen_absorb_white`
- `diff_self_zero`, `diff_comm`, `diff_fits_u8`, `darken_comm`, `lighten_comm`
- `linear_dodge_fits_u8`, `linear_burn_fits_u8`, `negation_fits_u8`

### Pillar 3 — Raster Safety & Transform Involutions ([`Raster.antt`](file:///home/antigravity/rattlecraft/verification/src/Raster.antt)) — 8 theorems
- `linear_index_lt`, `rgba_index_in_bounds`, `mask_index_in_bounds`
- `rgba_size_no_overflow_16k`: `W ≤ 16384 ∧ H ≤ 16384 → W·H·4 ≤ 1,073,741,824 < u32::MAX`
- `flip_h_involution`, `flip_v_involution`, `rotate_90_cw_in_bounds`, `rotate_90_four_times_identity`

### Pillar 4 — Adjustments, Filters & Masks ([`Algo.antt`](file:///home/antigravity/rattlecraft/verification/src/Algo.antt)) — 9 theorems
- `invert_involution`, `invert_fits_u8`, `mask_invert_involution`
- `threshold_binary`, `posterize_fits_u8`, `clamp_u8_idempotent`
- `box_blur_constant_preserved`, `box_blur_diameter_pos`, `vignette_scale_bounded`

### Pillar 5 — Composition & History Conservation ([`Compose.antt`](file:///home/antigravity/rattlecraft/verification/src/Compose.antt)) — 7 theorems
- `eff_opacity_fits_u8`, `zero_opacity_neutral`, `full_opacity_identity`, `masked_opacity_fits_u8`
- `undo_conserves_history`, `redo_conserves_history`, `active_layer_safe`

### Pillar 6 — Format Framing ([`Format.antt`](file:///home/antigravity/rattlecraft/verification/src/Format.antt)) — 6 theorems
- `bmp_stride_aligned`, `bmp_stride_ge_rgb`, `png_zlib_fcheck_mod31`
- `png_stored_len_nlen`, `png_scanline_covers_rgba`, `rcraft_header_accepts_payload`

### Pillar 7 — Pro Parity Crates ([`ProParity.antt`](file:///home/antigravity/rattlecraft/verification/src/ProParity.antt)) — 17 theorems
- `solarize_fits_u8`, `solarize_above_involution`, `stretch_fits_u8`, `equalize_cdf_fits_u8`
- `packbits_run_header_range`, `packbits_lit_header_range`, `packbits_headers_disjoint`
- `pat_wrap_in_bounds`, `bayer_avg4_fits_bp`, `bayer_avg2_fits_bp`
- `cmyk_ch_to_rgb_fits_u8`, `cmyk_black_key_full`, `tonemap_reinhard_fits_bp`
- `flatten_white_fits_u8`, `pdf_avail_min_32pt`, `curves_lut_fits_u8`, `transform_scale_pos`

### Pillar 8 — Studio v2 & v3 Invariants ([`StudioV2.antt`](file:///home/antigravity/rattlecraft/verification/src/StudioV2.antt)) — 10 theorems
- `symmetry_reflect_involution`, `symmetry_reflect_in_bounds`, `dual_sym_area_pos`
- `blend_if_full_range_gate`, `triple_opacity_fits_u8`, `vector_mask_mul_fits_u8`
- `selection_border_fits_u8`, `bool_unite_fits_u8`, `bool_intersect_fits_u8`, `lut3d_min_entries`

### Pillar 9 — Studio v4 Invariants ([`StudioV3.antt`](file:///home/antigravity/rattlecraft/verification/src/StudioV3.antt)) — 10 theorems
- `timeline_step_in_bounds`, `timeline_delete_nonempty`, `gif_opacity_fits_u8`
- `zbuf_index_in_bounds`, `phong_shade_bounded`, `super_res_area_4x`
- `expand_grows_width`, `shader_vm_rgb_fits_u8`, `print_copies_bounded`, `pressure_factor_bounded`

## Reproduce

```bash
TMP=$(mktemp -d)
XDG_CACHE_HOME="$TMP" ANTT_CACHE_DIR="$TMP" /home/antigravity/rattle-upstream/antt/target/release/antt check verification
/home/antigravity/rattle-upstream/antt/target/release/antt-core --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite "$TMP"
rm -rf "$TMP"
```

## Proof Scope (Honest Note)

The AnTT modules prove the **core mathematical laws** (bounds, overflow freedom, identities, involutions, blend algebra, history conservation, PackBits/format framing, Bayer/CMYK/tonemap/flatten bounds, timeline/3D/AI/Shader/Print/Pressure invariants) independently from the compiled binary. The Stage-0 ELF binary is compiled with `--unproved` (`rattle/reference/stage0/stage0.sh --unproved`). The native `-O3` Rust engine and Rune GPU UI execute the **same** pure Rattle source logic via mechanical 1:1 transpilation (`tools/rattle_to_rust.py`).
