# Proof files of RattleCraft (AnTT)

**No proof was checked for this version.** The program `antt` is not available in the environment
where this version was made. The files `StudioV5*.antt`, `StudioV5.antt` and `Complete.antt` are
new.
`antt` has never checked them. The comments at the top of `All.antt` and `Lib.antt` are changed. The
statements and proofs in the first nine files are not changed.

Other checks ran. A program in this repository read all files, tested each statement with numbers
and compared the definitions with the engine. These tests are not proofs. The page
[`docs/studio5/verification.md`](../docs/studio5/verification.md) describes them.

## Files

| File | Theorems | Subject |
| --- | --- | --- |
| [`Geom.antt`](src/Geom.antt) | 11 | Limits, rectangles, sampling positions, tiles |
| [`Color.antt`](src/Color.antt) | 22 | Interpolation, luma, blend formulas |
| [`Raster.antt`](src/Raster.antt) | 8 | Pixel indices, buffer size, flips, rotation |
| [`Algo.antt`](src/Algo.antt) | 9 | Invert, threshold, posterize, box blur |
| [`Compose.antt`](src/Compose.antt) | 7 | Layer opacity, history counts, active layer |
| [`Format.antt`](src/Format.antt) | 6 | BMP rows, PNG header values, RCRF header |
| [`ProParity.antt`](src/ProParity.antt) | 17 | Solarize, PackBits headers, CMYK, tone curve, limits |
| [`StudioV2.antt`](src/StudioV2.antt) | 10 | Symmetry, masks, 3D LUT |
| [`StudioV3.antt`](src/StudioV3.antt) | 10 | Timeline, 3D view, print, pressure |
| [`StudioV5Arith.antt`](src/StudioV5Arith.antt) | 13 | Division that rounds up, division that rounds to the nearest number, limits |
| [`StudioV5Raster.antt`](src/StudioV5Raster.antt) | 19 | Tiles, regions, pixel indices, common part of two intervals, canvas size, export size |
| [`StudioV5Color.antt`](src/StudioV5Color.antt) | 24 | Color mix, blend formulas without a result below zero, posterize, stretch |
| [`StudioV5History.antt`](src/StudioV5History.antt) | 21 | Undo stack with a limit, history jump, layer ids, paths, step budget |
| [`StudioV5Time.antt`](src/StudioV5Time.antt) | 24 | Frame times, drop-frame timecode, APNG sequence numbers |
| [`StudioV5Format.antt`](src/StudioV5Format.antt) | 28 | Chunk lengths, row padding, PackBits, PSD, PSB, WAV, ZIP, IPP |
| [`StudioV5Print.antt`](src/StudioV5Print.antt) | 7 | Pages of a poster with overlap |
| [`All.antt`](src/All.antt) | - | Value `rattlecraft_verified_suite` with 38 of the first 100 theorems |
| [`Complete.antt`](src/Complete.antt) | - | Value `rattlecraft_remaining_suite` with the other 62 |
| [`StudioV5.antt`](src/StudioV5.antt) | - | Value `studio_v5_suite` with all 136 new theorems |
| [`Lib.antt`](src/Lib.antt) | - | List of the modules |

The first nine files have 100 theorems. The new files have 136 theorems.

[`links.txt`](links.txt) names the definitions that have a public engine function.
[`vectors.tsv`](vectors.tsv) has values of these definitions for the Rust test.

## Last recorded run of `antt`

An earlier version of this page recorded this run for the first 100 theorems. Nobody repeated it for
this version.

| Item | Recorded value |
| --- | --- |
| Modules | 11 |
| Accepted declarations | 127 of 127, no holes, no warnings |
| Theorems | 100 |
| All libraries together | 132 modules, 3,728 declarations, 3.15 s |
| `antt-core --kernel both` for `rattlecraft_verified_suite` | passed, 1,444 items, 182 of them with the `nat` extension |
| Axioms | none |

The second check with `antt-core` starts at one value and checks only what this value uses. The
value `rattlecraft_verified_suite` names 38 theorems. A 39th theorem, `linear_index_lt`, is part of
their proofs. So the recorded second check did not cover the other 61 theorems.

## Check the proofs

You need the programs `antt` and `antt-core` and their library. `ANTT_HOME` is the `antt` directory
of the Rattle source tree. The mounts in [`antt-project.json`](antt-project.json) must point to
`$ANTT_HOME/lib` and `$ANTT_HOME/lib/native`. Run these commands in the root directory of the
repository.

```bash
TMP=$(mktemp -d)
export XDG_CACHE_HOME="$TMP" ANTT_CACHE_DIR="$TMP"
"$ANTT_HOME/target/release/antt" check verification
for value in All.rattlecraft_verified_suite Complete.rattlecraft_remaining_suite StudioV5.studio_v5_suite; do
  "$ANTT_HOME/target/release/antt-core" --kernel both --allow-native-ext nat --show "rattlecraft.$value" "$TMP"
done
rm -rf "$TMP"
```

The first command must report no error for all 20 files. The three `antt-core` runs must report
`passed`. After this, change the first section of this page, and remove the line "Not checked by
antt
in this environment" from the new files.

If `antt` rejects a new proof, the statement can still be true. The tests with numbers
support the statement, not the proof steps.

This command runs without `antt`. It is not a proof check.

```bash
python3 -I tools/check_proofs.py
```

## What the theorems do not show

- The theorems are about formulas with natural numbers. They are not about the compiled program.
- There is no mechanical connection between an `.antt` file and the engine source. A person wrote
  the formulas again in AnTT. `rust-engine/tests/verification_formulas.rs` compares values of 23
  definitions with the engine.
- `tools/rattle_to_rust.py` makes the Rust files in `rust-engine/src/rt_core/` from the Rattle files
  in `crates/`. It removes the `ensures` and `requires` lines. The Stage-0 program is built with
  `--unproved`. So no tool checks these contracts.
- `StudioV2.antt` and `StudioV3.antt` describe Rust code that people wrote by hand
  (`studio_pro3.rs`, `studio_pro4.rs`). This code does not come from Rattle.
- A subtraction in AnTT stops at 0. A subtraction of `u32` values in Rust stops the program or
  continues with a large number. A theorem with a subtraction can hide this difference.
  The new files have separate theorems for this.
- Nothing here covers calculations with `f32` or `f64` values.

## Audit of the first 100 theorems

Each theorem is true in all number tests. The table shows what each one states and how it agrees
with the engine. The groups are:

- *content* (59): the statement has a formula of the engine and gives information about it.
- *no content* (22): the statement follows from the form of the expression, for example
  `min x 255 <= 255`. It gives no information about the engine.
- *too strong* (15): the name, or the earlier version of this page, claimed more than the
  statement or the code gives.
- *duplicate* (4): the same statement as a different theorem.

### [`Geom.antt`](src/Geom.antt) (11 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `clamp_in_bounds` | `(v lo hi : ℕ) → lo ≤ hi → (lo ≤ clamp_n v lo hi) × (clamp_n v lo hi ≤ hi)` | `geom::clamp_u32` | content | Same formula as the engine. |
| `clamp_rect_x_contained` | `(doc_w rx rw : ℕ) → let x = min rx doc_w in let w = min rw (doc_w - x) in x + w ≤ doc_w` | `geom::clamp_rect` | content | Same formula for one axis. |
| `clamp_rect_y_contained` | `(doc_h ry rh : ℕ) → let y = min ry doc_h in let h = min rh (doc_h - y) in y + h ≤ doc_h` | `geom::clamp_rect` | content | Same formula for one axis. |
| `abs_diff_bounded` | `(a b : ℕ) → let d = (a - b) + (b - a) in (d ≤ a) ⊎ (d ≤ b)` | `geom::abs_diff_u32` | content | It gives a limit, not the value. |
| `min_comm_nat` | `(a b : ℕ) → min a b ≡ min b a` | none | no content | A law of `min`. It says nothing about the engine. |
| `max_comm_nat` | `(a b : ℕ) → max a b ≡ max b a` | none | no content | A law of `max`. It says nothing about the engine. |
| `min_le_max` | `(a b : ℕ) → min a b ≤ max a b` | none | no content | A law of `min` and `max`. It says nothing about the engine. |
| `bilinear_weights_sum_65536` | `(tx ty : ℕ) → tx ≤ 256 → ty ≤ 256 → (256 - tx) * (256 - ty) + tx * (256 - ty) + (256 - tx) * ty + tx * ty ≡ 65536` | `geom::bilinear_sample` | content | Same weights as the engine. |
| `nearest_coord_in_bounds` | `(dst_idx dst_dim src_dim : ℕ) → 0 < dst_dim → 0 < src_dim → dst_idx < dst_dim → (dst_idx * src_dim) / dst_dim < src_dim` | `geom::nearest_coord` | content | Same formula. The third hypothesis makes the first one unnecessary. |
| `tiles_needed_covers` | `(dim : ℕ) → 0 < dim → dim ≤ ((dim - 1) / TILE_SIZE + 1) * TILE_SIZE` | `geom::tiles_needed` | content | Only the cover. It does not say that the number is the smallest one. See `tile_count_256` and `tile_not_empty`. |
| `zoom_fit_clamped` | `(z : ℕ) → (100 ≤ clamp_n z 100 640000) × (clamp_n z 100 640000 ≤ 640000)` | `geom::fit_zoom_bp` | no content | `clamp_in_bounds` with two constants. It says nothing about the zoom that fits. |

### [`Color.antt`](src/Color.antt) (22 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `lerp_u8_fits_u8` | `(d s a : ℕ) → d ≤ 255 → s ≤ 255 → a ≤ 255 → lerp_u8 d s a ≤ 255` | `color::lerp_u8` | content | Same formula. The result can still be outside the two input values. See `lerp_lower` and `lerp_upper`. |
| `lerp_u8_alpha_zero` | `(d s : ℕ) → d ≤ 255 → lerp_u8 d s 0 ≡ d` | `color::lerp_u8` | content | Same formula. True also for larger numbers. |
| `lerp_u8_alpha_full` | `(d s : ℕ) → s ≤ 255 → lerp_u8 d s 255 ≡ s` | `color::lerp_u8` | content | Same formula. True also for larger numbers. |
| `luma_u8_fits_u8` | `(r g b : ℕ) → r ≤ 255 → g ≤ 255 → b ≤ 255 → luma_u8 r g b ≤ 255` | `color::luma_u8` | content | Same formula. `studio_pro3.rs` has a second luma formula that is not covered. |
| `luma_black` | `luma_u8 0 0 0 ≡ 0` | `color::luma_u8` | content | One value. |
| `luma_white` | `luma_u8 255 255 255 ≡ 255` | `color::luma_u8` | content | One value. |
| `multiply_fits_u8` | `(d s : ℕ) → d ≤ 255 → s ≤ 255 → blend_multiply d s ≤ 255` | `color::blend_channel` | content | Same formula as the engine. |
| `multiply_comm` | `(d s : ℕ) → blend_multiply d s ≡ blend_multiply s d` | `color::blend_channel` | content | Same formula as the engine. |
| `multiply_identity_white` | `(d : ℕ) → d ≤ 255 → blend_multiply d 255 ≡ d` | `color::blend_channel` | content | Same formula as the engine. |
| `multiply_absorb_black` | `(d : ℕ) → blend_multiply d 0 ≡ 0` | `color::blend_channel` | content | Same formula as the engine. |
| `screen_fits_u8` | `(d s : ℕ) → blend_screen d s ≤ 255` | `color::blend_channel` | no content | True for each `255 - x`. A result below zero in the engine is hidden, because the subtraction in AnTT stops at 0. See `screen_stays_above_zero`. |
| `screen_comm` | `(d s : ℕ) → blend_screen d s ≡ blend_screen s d` | `color::blend_channel` | content | Same formula as the engine. |
| `screen_identity_black` | `(d : ℕ) → d ≤ 255 → blend_screen d 0 ≡ d` | `color::blend_channel` | content | Same formula as the engine. |
| `screen_absorb_white` | `(d : ℕ) → blend_screen d 255 ≡ 255` | `color::blend_channel` | content | Same formula as the engine. |
| `diff_self_zero` | `(d : ℕ) → blend_diff d d ≡ 0` | `color::blend_channel` | content | Same value as the engine. |
| `diff_comm` | `(d s : ℕ) → blend_diff d s ≡ blend_diff s d` | `color::blend_channel` | content | Same value as the engine. |
| `diff_fits_u8` | `(d s : ℕ) → d ≤ 255 → s ≤ 255 → blend_diff d s ≤ 255` | `color::blend_channel` | content | Same value as the engine. |
| `darken_comm` | `(d s : ℕ) → min d s ≡ min s d` | `color::blend_channel` | duplicate | The same statement as `min_comm_nat`. |
| `lighten_comm` | `(d s : ℕ) → max d s ≡ max s d` | `color::blend_channel` | duplicate | The same statement as `max_comm_nat`. |
| `linear_dodge_fits_u8` | `(d s : ℕ) → blend_linear_dodge d s ≤ 255` | `color::blend_channel` | no content | True for each `min x 255`. |
| `linear_burn_fits_u8` | `(d s : ℕ) → d ≤ 255 → s ≤ 255 → blend_linear_burn d s ≤ 255` | `color::blend_channel` | content | Same formula as the engine. |
| `negation_fits_u8` | `(d s : ℕ) → blend_negation d s ≤ 255` | `color::blend_channel` | no content | True for each `255 - x`. |

### [`Raster.antt`](src/Raster.antt) (8 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `linear_index_lt` | `(W H x y : ℕ) → x < W → y < H → y * W + x < W * H` | `raster::Surface`, `raster::Mask8` | content | Index arithmetic of a buffer in row order. |
| `rgba_index_in_bounds` | `(W H x y : ℕ) → x < W → y < H → (rgba_index W x y + 3 < W * H * 4) × (rgba_index W x y + 4 ≤ W * H * 4)` | `raster::rgba_index` | content | Same formula as the engine. |
| `mask_index_in_bounds` | `(W H x y : ℕ) → x < W → y < H → mask_index W x y < W * H` | `raster::Mask8::get` | content | Same formula as the engine. |
| `rgba_size_no_overflow_16k` | `(W H : ℕ) → W ≤ MAX_DIM → H ≤ MAX_DIM → (W * H * 4 ≤ 1073741824) × (W * H * 4 < U32_MAX)` | `raster::Surface::new` | content | Same limit as `MAX_DIM`. An export can have sides up to 32768 and is not covered. |
| `flip_h_involution` | `(W x : ℕ) → x < W → (W - 1) - ((W - 1) - x) ≡ x` | `raster::Surface::flip_h` | content | Index arithmetic only. |
| `flip_v_involution` | `(H y : ℕ) → y < H → (H - 1) - ((H - 1) - y) ≡ y` | `raster::Surface::flip_v` | content | Index arithmetic only. |
| `rotate_90_cw_in_bounds` | `(W H x y : ℕ) → x < W → y < H → (H - 1 - y < H) × (x < W)` | `raster::Surface::rotate_90_cw` | too strong | The second part is the first hypothesis. Only the first part has content. |
| `rotate_90_four_times_identity` | `(W H x y : ℕ) → x < W → y < H → four rotations of the point (x, y) give (x, y)` | `raster::Surface::rotate_90_cw` | content | Index arithmetic only. |

### [`Algo.antt`](src/Algo.antt) (9 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `invert_involution` | `(v : ℕ) → v ≤ 255 → invert_u8 (invert_u8 v) ≡ v` | `algo::apply_invert_pixel` | content | Same formula as the engine. |
| `invert_fits_u8` | `(v : ℕ) → invert_u8 v ≤ 255` | `algo::apply_invert_pixel` | no content | True for each `255 - x`. |
| `mask_invert_involution` | `(m : ℕ) → m ≤ 255 → (255 - (255 - m)) ≡ m` | `raster::Mask8::invert` | duplicate | The same statement as `invert_involution`. |
| `threshold_binary` | `(l thr : ℕ) → (threshold_u8 l thr ≡ 0) ⊎ (threshold_u8 l thr ≡ 255)` | `algo::apply_threshold_pixel` | no content | It follows from the form of the definition. |
| `posterize_fits_u8` | `(v lv : ℕ) → posterize_u8 v lv ≤ 255` | `algo::apply_posterize_ch` | no content | True for each `min x 255`. `posterize_needs_no_limit` shows that the limit is not necessary. |
| `clamp_u8_idempotent` | `(v : ℕ) → clamp_u8 (clamp_u8 v) ≡ clamp_u8 v` | `color::clamp_u8_u32` | content | Same formula as the engine. |
| `box_blur_constant_preserved` | `(r c : ℕ) → ((2 * r + 1) * c) / (2 * r + 1) ≡ c` | `algo::box_blur_once` | content | One pixel far from the edge. Pixels at an edge are not covered. |
| `box_blur_diameter_pos` | `(r : ℕ) → 0 < 2 * r + 1` | `algo::box_blur_once` | no content | It follows from the form of the expression. |
| `vignette_scale_bounded` | `(falloff : ℕ) → 100 - min falloff 100 ≤ 100` | `algo::vignette_filter` | no content | True for each `100 - x`. |

### [`Compose.antt`](src/Compose.antt) (7 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `eff_opacity_fits_u8` | `(op fill_op : ℕ) → op ≤ 255 → fill_op ≤ 255 → eff_opacity op fill_op ≤ 255` | `compose` (layer opacity) | content | Same formula as the engine. |
| `zero_opacity_neutral` | `(fill_op : ℕ) → eff_opacity 0 fill_op ≡ 0` | `compose` (layer opacity) | content | Same formula as the engine. |
| `full_opacity_identity` | `(op : ℕ) → op ≤ 255 → eff_opacity op 255 ≡ op` | `compose` (layer opacity) | content | Same formula as the engine. |
| `masked_opacity_fits_u8` | `(eff_op m : ℕ) → eff_op ≤ 255 → m ≤ 255 → (eff_op * m + 127) / 255 ≤ 255` | `compose` (layer mask) | content | Same formula as the engine. |
| `undo_conserves_history` | `(past future : ℕ) → 0 < past → (past - 1) + (future + 1) ≡ past + future` | `engine::HistoryStack::undo` | too strong | It counts states. It says nothing about their order or content, or about the limit of the stack. See `StudioV5History.antt`. |
| `redo_conserves_history` | `(past future : ℕ) → 0 < future → (past + 1) + (future - 1) ≡ past + future` | `engine::HistoryStack::redo` | too strong | The same as `undo_conserves_history`. |
| `active_layer_safe` | `(active len : ℕ) → 0 < len → min active (len - 1) < len` | `compose`, `engine` | content | Same formula as the limit of the layer index. |

### [`Format.antt`](src/Format.antt) (6 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `bmp_stride_aligned` | `(w : ℕ) → bmp_row_stride w % 4 ≡ 0` | `format::bmp_row_stride` | content | Same formula as the engine. |
| `bmp_stride_ge_rgb` | `(w : ℕ) → w * 3 ≤ bmp_row_stride w` | `format::bmp_row_stride` | content | Same formula as the engine. |
| `png_zlib_fcheck_mod31` | `(120 * 256 + 1) % 31 ≡ 0` | `format::encode_png_rgba` | content | One value: the header bytes 0x78 0x01. |
| `png_stored_len_nlen` | `(len : ℕ) → len ≤ 65535 → len + (65535 - len) ≡ 65535` | `format::encode_png_rgba` | content | The engine writes the complement as `!len`. This is the same number. |
| `png_scanline_covers_rgba` | `(W H : ℕ) → H * (W * 4) ≤ H * (1 + W * 4)` | `format::encode_png_rgba` | no content | It follows from `x <= 1 + x`. |
| `rcraft_header_accepts_payload` | `(payload : ℕ) → RCRF_HEADER_LEN ≤ RCRF_HEADER_LEN + payload` | `format::decode_rcraft` | no content | `28 <= 28 + payload`. It says nothing about the reader. |

### [`ProParity.antt`](src/ProParity.antt) (17 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `solarize_fits_u8` | `(v thr : ℕ) → v ≤ 255 → solarize_u8 v thr ≤ 255` | `retouch::solarize_channel` | content | Same formula as the engine. |
| `solarize_above_involution` | `(v : ℕ) → v ≤ 255 → 255 - (255 - v) ≡ v` | `retouch::solarize_channel` | too strong | The statement has no threshold. It is `invert_involution`. Solarize is not its own inverse: with the threshold 128, 200 gives 55 and 55 stays 55. |
| `stretch_fits_u8` | `(v lo hi : ℕ) → clamp_u8 (((v - lo) * 255) / (max (hi - lo) 1)) ≤ 255` | `retouch::stretch_channel_u8` | no content | True for each `min x 255`. The formula does not have the rounding term of the engine. See `stretch_needs_no_limit`. |
| `equalize_cdf_fits_u8` | `(acc total : ℕ) → acc ≤ total → 0 < total → (acc * 255) / total ≤ 255` | `retouch::equalize_surface` | content | Only the size of one table entry. |
| `packbits_run_header_range` | `(r : ℕ) → 3 ≤ r → r ≤ 128 → (129 ≤ 257 - r) × (257 - r ≤ 254)` | `psd::packbits_run_header` | content | Same formula as the engine. |
| `packbits_lit_header_range` | `(l : ℕ) → 1 ≤ l → l ≤ 128 → l - 1 ≤ 127` | `psd::packbits_lit_header` | content | Same formula. The first hypothesis is not necessary. |
| `packbits_headers_disjoint` | `(r l : ℕ) → 3 ≤ r → r ≤ 128 → 1 ≤ l → l ≤ 128 → l - 1 < 257 - r` | `psd::packbits_encode_row` | content | Same formulas. Two hypotheses are not necessary. |
| `pat_wrap_in_bounds` | `(coord dim : ℕ) → 0 < dim → coord % dim < dim` | `presets::pat_wrap_coord` | content | Same formula for coordinates from 0. |
| `bayer_avg4_fits_bp` | `(a b c d : ℕ) → a ≤ 10000 → b ≤ 10000 → c ≤ 10000 → d ≤ 10000 → (a + b + c + d) / 4 ≤ 10000` | `presets::decode_rcraw_bayer` | content | Only the size of a mean value of 4 numbers. |
| `bayer_avg2_fits_bp` | `(a b : ℕ) → a ≤ 10000 → b ≤ 10000 → (a + b) / 2 ≤ 10000` | `presets::decode_rcraw_bayer` | content | Only the size of a mean value of 2 numbers. |
| `cmyk_ch_to_rgb_fits_u8` | `(c k : ℕ) → c ≤ 10000 → k ≤ 10000 → ((10000 - c) * (10000 - k) * 255 + 50000000) / 100000000 ≤ 255` | `colormode::cmyk_to_rgb_bp` | content | Same formula as the engine. |
| `cmyk_black_key_full` | `10000 - 0 ≡ 10000` | `colormode::rgb_to_cmyk_bp` | no content | `10000 - 0 = 10000`. It says nothing about the conversion. |
| `tonemap_reinhard_fits_bp` | `(v : ℕ) → (v * 10000) / (10000 + v) ≤ 10000` | `colormode` (tone curve) | content | Reinhard only. The ACES curve is not covered. |
| `flatten_white_fits_u8` | `(c a : ℕ) → c ≤ 255 → a ≤ 255 → (c * a + 255 * (255 - a) + 127) / 255 ≤ 255` | `presets::flatten_rgb_on_white` | content | Same formula as the engine. |
| `pdf_avail_min_32pt` | `(pw : ℕ) → 3200 ≤ max (pw - 7200) 3200` | `presets::pdf_fit_rect_x100` | no content | True for each `max x 3200`. The formula has a fixed margin; the engine has a margin as argument. |
| `curves_lut_fits_u8` | `(y : ℕ) → clamp_u8 y ≤ 255` | `protools::build_curves_lut` | no content | True for each `min x 255`. It says nothing about the curve. |
| `transform_scale_pos` | `0 < 10000` | none | no content | `0 < 10000`. It has no connection to a transform. |

### [`StudioV2.antt`](src/StudioV2.antt) (10 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `symmetry_reflect_involution` | `(w x : ℕ) → x < w → (w - 1) - ((w - 1) - x) ≡ x` | `studio_pro3::symmetry_points` | too strong | The engine calculates with `f32` values. The statement is for whole numbers and is the same as `flip_h_involution`. |
| `symmetry_reflect_in_bounds` | `(w x : ℕ) → x < w → (w - 1) - x < w` | `studio_pro3::symmetry_points` | too strong | The engine calculates with `f32` values. The statement is for whole numbers. |
| `dual_sym_area_pos` | `(w h : ℕ) → 0 < w → 0 < h → 0 < w * h` | none | no content | A product of positive numbers. It says nothing about symmetry. |
| `blend_if_full_range_gate` | `(l : ℕ) → l ≤ 255 → (255 * l) / 255 ≡ l` | `studio_pro3::blend_if_factor` | too strong | `255 * l / 255 = l`. It says nothing about the Blend If ranges. |
| `triple_opacity_fits_u8` | `(op m g : ℕ) → op ≤ 255 → m ≤ 255 → g ≤ 255 → (op * m * g) / (255 * 255) ≤ 255` | `studio_pro3.rs` (compositor) | content | Same formula as the engine. |
| `vector_mask_mul_fits_u8` | `(m vm : ℕ) → m ≤ 255 → vm ≤ 255 → (m * vm) / 255 ≤ 255` | `studio_pro3.rs` (compositor) | content | Same formula as the engine. |
| `selection_border_fits_u8` | `(outer inner : ℕ) → outer ≤ 255 → outer - inner ≤ 255` | `studio_pro3::selection_border` | no content | True for each `x - y` with `x <= 255`. |
| `bool_unite_fits_u8` | `(a b : ℕ) → a ≤ 255 → b ≤ 255 → max a b ≤ 255` | `studio_pro3::PathBoolOp` | too strong | Only the size of a `max`. Subtract and Exclude are not covered. |
| `bool_intersect_fits_u8` | `(a b : ℕ) → a ≤ 255 → min a b ≤ 255` | `studio_pro3::PathBoolOp` | too strong | Only the size of a `min`. Subtract and Exclude are not covered. |
| `lut3d_min_entries` | `(n : ℕ) → 2 ≤ n → 8 ≤ n * n * n` | `studio_pro3::Lut3D` | content | Only the smallest number of entries. There is no upper limit, and `parse_cube` overflows for a large size. |

### [`StudioV3.antt`](src/StudioV3.antt) (10 theorems)

| Theorem | What it states | Engine | Group | Finding |
| --- | --- | --- | --- | --- |
| `timeline_step_in_bounds` | `(idx n : ℕ) → 0 < n → (idx + 1) % n < n` | `studio_pro4::TimelineState::step_next` | content | Same formula as the engine. |
| `timeline_delete_nonempty` | `(n : ℕ) → 2 ≤ n → 1 ≤ n - 1` | `studio_pro4::TimelineState::delete_frame` | content | Same condition as the engine. |
| `gif_opacity_fits_u8` | `(a op : ℕ) → a ≤ 255 → op ≤ 100 → (a * op) / 100 ≤ 255` | `studio_pro4::export_animated_gif` | too strong | It needs `op <= 100`. The engine does not limit `opacity_pct`. |
| `zbuf_index_in_bounds` | `(w h x y : ℕ) → x < w → y < h → y * w + x < w * h` | `studio_pro4.rs` (3D view) | duplicate | The same statement as `linear_index_lt`. |
| `phong_shade_bounded` | `(diff : ℕ) → diff ≤ 1000 → 240 + (780 * diff) / 1000 ≤ 1020` | `studio_pro4.rs` (3D view) | too strong | A model with whole numbers of an `f32` formula. Only the upper limit. |
| `super_res_area_4x` | `(w h : ℕ) → (2 * w) * (2 * h) ≡ 4 * (w * h)` | `studio_pro4::ai_super_res_2x` | too strong | The engine limits each side to 4096. So an image with a width of 3000 does not get 4 times the area. |
| `expand_grows_width` | `(w pad : ℕ) → 1 ≤ pad → w < w + 2 * pad` | `studio_pro4::ai_generative_expand` | too strong | The engine limits the width to 4096. So the width can also become smaller. |
| `shader_vm_rgb_fits_u8` | `(v : ℕ) → min v 255 ≤ 255` | `studio_pro4::run_shader_vm` | no content | True for each `min x 255`. |
| `print_copies_bounded` | `(c : ℕ) → 1 ≤ c → min c 99 ≤ 99` | `studio_pro4::PrintQueueState` | too strong | Only the upper limit. The engine also uses the lower limit 1. |
| `pressure_factor_bounded` | `(m : ℕ) → m ≤ 1000 → 280 + (720 * m) / 1000 ≤ 1000` | `studio_pro4::PressureCurve` | too strong | A model with whole numbers of an `f32` formula. Only the upper limit. |

## Corrected claims

The earlier version of this page had these claims. They were too strong or not correct.

| Earlier claim | Correction |
| --- | --- |
| "All core mathematical invariants are machine-checked" | The files have 100 theorems about selected formulas. 22 of them have no content about the engine. |
| The second check covers the suite | It covers 39 of the 100 theorems. |
| Theorems show overflow freedom | Only `rgba_size_no_overflow_16k` and the index theorems do this. The subtraction in AnTT hides a result below zero. In the engine, Soft Light has this error. |
| "Blend algebra" | 8 of the 34 blend modes have a theorem. |
| "Machine-checked" for solarize as its own inverse | `solarize_above_involution` has no threshold. Solarize is not its own inverse. |
| Super resolution gives 4 times the area | Only for sides up to 2048. The engine limits each side to 4096. |
| Engine and user interface use the same Rattle source 1:1 | Only `rt_core` comes from Rattle. The other modules are written by hand. |
