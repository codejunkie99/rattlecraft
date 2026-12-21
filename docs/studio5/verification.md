# Proof files and their tests

## Purpose

The directory `verification/` has theorems in the proof language AnTT. The checker `antt` accepts
all files. The page [`verification/VERIFICATION.md`](../../verification/VERIFICATION.md) has the
result of the run, the list of the files, the audit of the first 100 theorems and the commands.

Studio v5 adds 144 theorems in seven files. They are about whole-number formulas of the engine and
of the file formats. This page describes the tests that run in addition to the checker:

- a program that reads the AnTT files and tests each statement with numbers:
  `tools/check_proofs.py`;
- a Rust test that compares the definitions with the engine:
  `rust-engine/tests/verification_formulas.rs`.

These tests are not proofs. A test with numbers can miss a false case. They show that a statement
says what it should say about the engine, which `antt` cannot show.

| File | Theorems | Engine code |
| --- | ---: | --- |
| `StudioV5Arith.antt` | 13 | Division, rounding and limits for the other files |
| `StudioV5Raster.antt` | 19 | `rt_core::geom`, `rt_core::raster`, export size |
| `StudioV5Color.antt` | 29 | `studio5::edit::mix`, `rt_core::color`, posterize, stretch |
| `StudioV5History.antt` | 24 | `StudioSession`, `HistoryStack`, `Document`, `IoPolicy`, step budget of the shader |
| `StudioV5Time.antt` | 24 | `studio5::motion` (frame times, timecode, APNG) |
| `StudioV5Format.antt` | 28 | BMP, PNG, PSD, ZIP; project, WAV and IPP lengths |
| `StudioV5Print.antt` | 7 | `studio5::print::layout::tiles` |

`StudioV5.antt` has one value with all 144 theorems. `Complete.antt` has one value with the 62
theorems of the first nine files that the old value does not name.

## Commands

This area adds no engine command. The tools are:

```bash
python3 -I tools/check_proofs.py                  # all checks
python3 -I tools/check_proofs.py --syntax         # only syntax, names and steps
python3 -I tools/check_proofs.py --self-test      # also check that files with errors are rejected
python3 -I tools/check_proofs.py --changes        # also count the changes of statements that are found
python3 -I tools/check_proofs.py --write-vectors  # write verification/vectors.tsv again
python3 -I tools/check_proofs.py --table          # print the table at the end of this page
python3 -I tools/check_proofs.py --notes          # print hypotheses that seem not to be necessary
cargo test --locked --manifest-path rust-engine/Cargo.toml --test verification_formulas
```

`--samples 10` uses ten times more numbers. `--seed 2` uses different random numbers. The exit
status is 0 without an error and 1 with an error. The program needs only Python 3. It writes a file
only with `--write-vectors`.

## Session state

This area has no session state.

## File formats

**A copy of each statement.** The lines before a definition or a theorem can start with `--@`. They
give the same formula a second time, in the syntax of Python expressions:

```text
--@ def packbits_max(n) = n + (n + 127) / 128
--@ forall l: 1 <= l => 1 + l <= packbits_max(l)
--@ engine rt_core::psd::packbits_encode_row
--@ engine ?studio5::psd::codec::row_bytes
```

- `;` separates hypotheses. `=>` starts the conclusion. The next line starts with `--@   ` when a
  statement needs more than one line.
- `/` rounds down. `a - b` is an error if `b` is larger than `a`. A copy must write `monus(a, b)`
  where the statement needs the result 0. So the copy shows each place where a `u32` subtraction in
  Rust can go below zero.
- `engine` names the public Rust functions. Each function must exist, and the Rust test must name
  the theorem. A `?` means that the function is in a different branch.

**`verification/links.txt`** names the definitions with a public engine function. Each line has the
definition, the function, and a limit for each argument. A step after the limit (`255/5`) adds a
hash of the complete table.

**`verification/vectors.tsv`** has the values. The program calculates them from the AnTT text. A
line has the name, the arguments and the result, or the name, the ranges, the number of values and
the hash. The hash starts with `0xCBF29CE484222325`. For each value `v` in the order of the
arguments, `h = ((h xor v) * 0x100000001B3) mod 2^64`. A division by zero has the value `2^64 - 1`.

## Checks

### The checker program

All results are for the files of this version.

1. **Syntax and names.** The program accepted the 11 files that existed before and the 9 new files.
   It checks the module header, imports, definitions, theorem types, records, parentheses, the order
   of the names, the number of arguments and duplicate names. It accepts only the part of AnTT that
   the first files use.
2. **Test of the program itself.** The program made 50 files with a typical error. It rejected all
   50, each with the correct kind of message. It also removed one random word or symbol from a file
   200 times and rejected all 200 files.
3. **Steps.** The program calculated the statement of each intermediate step and compared it with
   the text. It derived 307 `omega` steps and 7 of 17 `grind` steps again with its own arithmetic,
   from only the facts that the step names. The new files have no `grind` step. Ten `grind` steps of
   the first files are not derived. Only the numbers test them.
4. **Numbers.** Each theorem was tested with all small numbers (up to 30,000 samples), with a grid
   of the constants in the statement plus and minus 1 (up to 15,000 samples), and with 3,000 random
   samples that satisfy the hypotheses. The random numbers have up to 40 bits before the program
   changes them to satisfy a hypothesis. The 236 theorems had 7,338,103 samples. In 5,445,520 of
   them all hypotheses were true. No statement was false.
5. **Copies.** The 144 new theorems and 30 definitions agree with their copies for each sample.
6. **Library lemmas.** The files use nine lemmas of the AnTT library. Their types come from their
   use in the first files. The numbers show that these types are true statements.
7. **Changed statements.** The program made 1,461 small changes in the statements of the new
   theorems, for example a different number or `<` in place of `≤`. The checks detected 1,295 of
   them. For the other 166, no sample made the changed statement false. For example, `4294967294 <
   300000 * 300000` is also true.
8. **SMT solver.** None ran. `z3`, `cvc5`, `cvc4` and `yices` are not installed.

### The Rust test

`rust-engine/tests/verification_formulas.rs` has 20 tests. All passed in a test build of this
branch. A test build stops at an integer overflow and at an unsigned result below zero. After this
run, the session part of `undo_stacks_keep_the_newest_states_in_order` changed. The new form reads
the states with undo and redo, because another branch changes the type of the history list. The new
form was not compiled and did not run in this branch.

- `vectors_agree_with_the_engine` compares 505 samples and 14 complete tables with 1,511,776 values.
  They belong to 23 definitions.
- The other tests check the conclusions of the theorems on the engine functions: all pixels of 1,105
  document sizes are in exactly one tile; all intersections of small intervals; 200,000 random color
  mixes and 32,768 critical ones; 33 blend modes for all pairs of values, and Soft Light for the
  pairs outside of the defect below; `HistoryStack` with the limits 4, 5 and 9, and the session with
  its own limit; 300 random history jumps; 300 changes of a layer list; all path lists with up to
  six components from `a`, `..` and `.`; sizes of BMP, PNG, PackBits rows and ZIP files; ZIP
  comments up to 65,535 bytes.

### Functions of other branches

Thirteen engine names have the mark `?`, because the code is in other branches. Four definitions for
the timecode are in `links.txt` with this mark. The Rust test leaves them out (list `WAITING`).
After the merge, `check_proofs.py` lists each of these functions that exists. Then do these steps:

1. Connect the four timecode definitions in the Rust test, as below. Remove them from `WAITING`.
2. Remove the `?` marks from `links.txt` and from the AnTT files, and name the theorems in the
   comment above a test. `check_proofs.py` reports each theorem that no test names.

```rust
use rattlecraft_engine::studio5::motion::time::FrameRate;

fn rate(name: &str) -> FrameRate {
    if name.contains("60") { FrameRate::new(60_000, 1001).unwrap() } else { FrameRate::NTSC }
}

/// The number of the timecode of a frame, as if no number was left out.
fn label(r: FrameRate, frame: u64) -> u64 {
    let text = r.timecode(frame as i64, true);
    let p: Vec<u64> = text.split([':', ';']).map(|f| f.parse().unwrap()).collect();
    ((p[0] * 60 + p[1]) * 60 + p[2]) * r.nominal() as u64 + p[3]
}

/// The frame of a timecode number. `None` for a timecode that does not exist.
fn frame(r: FrameRate, label: u64) -> Option<u64> {
    let fps = r.nominal() as u64;
    let s = label / fps;
    let text = format!("{:02}:{:02}:{:02};{:02}", s / 3600, s / 60 % 60, s % 60, label % fps);
    r.parse_timecode(&text, true).ok().map(|f| f as u64)
}

// In `engine`:
"StudioV5Time.df_label" | "StudioV5Time.df60_label" => label(rate(name), a[0]),
"StudioV5Time.df_frame" | "StudioV5Time.df60_frame" => return frame(rate(name), a[0]),
// In `vectors_agree_with_the_engine`, before the comparison of a sample:
if name.ends_with("_frame") && engine(name, &a).is_none() {
    continue; // This timecode does not exist.
}
```

This code was not compiled. Its types come from the source of the motion branch.

### Independent comparison

A script outside of the repository compared the AnTT definitions with other programs:

| Definition | Other program | Result |
| --- | --- | --- |
| `df_label`, `df_frame` (29.97) | ffmpeg: frame number in the timecode track of a MOV file | 30 timecodes, equal |
| `df60_label`, `df60_frame` (59.94) | ffmpeg, the same method | 20 timecodes, equal |
| `dib_stride` | Pillow: size of BMP files with 1, 8 and 24 bits | 417 files, equal |
| `packed_row` | Pillow: row sizes of TIFF files with 1, 8, 16 and 24 bits | 356 files, equal |
| `packbits_max` | libtiff through Pillow: size of packed rows | 300 rows, none above the limit |
| `zip_size` | Python `zipfile`, files without compression | 200 archives, equal |
| `riff_size` with the header value 36 | ffmpeg: size field and file size of WAV files with 1 to 21 samples of 8 bits | 21 files, equal |
| `apng_fctl`, `apng_fdat` | ffmpeg: sequence numbers of files with 2 and 7 frames | 2 files, equal |
| `stored_zlib` | Python `zlib`, level 0 | Not comparable: this library uses more and smaller blocks. The Rust test compares the formula with the engine. |

## Defects in the engine

The formulas and tests showed these defects. The last column tells if this version corrects them.

| Function | Defect | State |
| --- | --- | --- |
| `rt_core::color::blend_channel`, Soft Light | For a base value up to 63 and a blend value of 128 or more, `16 * x - 12 * 255` went below zero for 8,192 of 65,536 pairs. | corrected |
| `rt_core::format::decode_rcraft` | A layer id of 4294967295 overflowed the next id. The reader accepted two layers with the same id. | corrected |
| `rt_core::psd::decode_psd` | After a layer record without pixels, the next id could be the id of an existing layer. The size of a layer was calculated in 32 bits. | corrected |
| `rt_core::psd::encode_psd` | A resolution of 65536 or more lost its upper bits. | corrected, limit 65535 |
| `studio_pro3::Lut3D::parse_cube` | `LUT_3D_SIZE 4194304` overflowed the size of the table. | corrected, 2 to 256 points |
| `rt_core::vector::rasterize_shape` | The end of a shape that is left of the image or above it was negative, and the conversion to `u32` gave more than 4,000,000,000 columns. A very large ellipse overflowed 64 bits. | corrected |
| Brush, gradient and retouch functions of `rt_core` | Differences of coordinates near the limits of `i32` overflowed. A radius above 2,147,483,647 became negative. | corrected, limits `MAX_COORD` and `MAX_DIM` |
| `rt_core::algo::add_noise`, `render_clouds` | A seed near 4294967295 overflowed. | corrected |
| `studio_pro4::ai_super_res_2x` | The function limits each side to 4096. A width of 3000 gives 4096 and not 6000, and the height still doubles. | open |
| `studio_pro4::ai_generative_expand` | A width of 5000 becomes 4096. The image gets smaller. | open |

A Python program compared the new Soft Light formula with the W3C formula in real numbers for all
65,536 pairs. The largest difference is 0.502 levels, and no intermediate value leaves `0..2^32`.
The simpler order `((16 * x * x + 260100 - 3060 * x) / 255) * x / 255` has differences up to 1.98
levels because it cuts off three times, so the engine keeps the curve in steps of 1/255 level.

No Rust test covers the corrections of this table yet.

## Performance

Measured on the shared machine of this version, one run each, while other programs ran.

| Command | Time |
| --- | ---: |
| `check_proofs.py --syntax` | 0.2 s |
| `check_proofs.py` | 13.9 s |
| `check_proofs.py --self-test --changes --notes` | 34.2 s |
| Rust test, without the build | 0.26 s |

## Limits

- `tools/check_proofs.py` does not check proofs. Only `antt` does this.
- The program uses its own arithmetic for `omega`. Products and quotients of variables are opaque
  there. The real tactic can accept more. It can also reject a step that this program accepts.
- The theorems are about natural numbers. They do not cover `f32` and `f64` calculations. The page
  layout of the print area uses `f64` values with a tolerance of 0.001.
- There is no mechanical connection between AnTT and Rust. The Rust test compares values.
- The theorems about the shader budget, WAV, APNG, IPP, poster pages and the project container use
  the published formats or a general rule. No engine code for them was in this checkout, so no Rust
  test connects them.
- The complete test suite of the engine did not run in this branch.
- `antt-project.json` has no list of source files. A new file needs only a `pub mod` line in
  `verification/src/Lib.antt`.

### Decisions

- The new files use only constructs of the first files. They have no recursion and no case analysis.
- Each `omega` call names the facts that it uses. This makes a rejected step easier to find.
- The statement of `rattlecraft_verified_suite` did not change. New values have the other theorems.

### Proposed Rattle functions

These pure functions would connect the proofs and the engine better. Each one is now a formula
inside a larger function, or it is in Rust code that does not come from Rattle.

| Function in Rattle | Definition in AnTT | Use |
| --- | --- | --- |
| `geom::div_up(n, k)` | `div_up` | tiles, pages, blocks, padding |
| `geom::tile_end(dim, size, t)` | `tile_end` | region renderer |
| `geom::meet_len(a, m, b, n)` | `meet_len` | `intersect_rect` |
| `color::mix_channel(x, y, wa, wb)` | `mix_channel` | `studio5::edit::mix` |
| `format::dib_stride(bits)` | `dib_stride` | BMP with all bit depths |
| `format::packed_row(bits)` | `packed_row` | PSD and TIFF rows |
| `psd::packbits_max(n)` | `packbits_max` | buffer size, and the 16-bit limit of PSD |
| `engine::undo_len(pushes, limit)` | `undo_len` | history limit |
| `time::frame_start`, `time::frame_at` | `frame_start`, `frame_at` | frame times without drift |
| `time::df_label`, `time::df_frame` | `df_label`, `df_frame` | drop-frame timecode |

## Check after a change

1. Run `python3 -I tools/check_proofs.py`. It needs only Python.
2. Run `tools/verify-antt.sh`. [`verification/VERIFICATION.md`](../../verification/VERIFICATION.md)
   describes how to build the checker.
3. Record the numbers of the run in `VERIFICATION.md`.

## Tests of each new theorem

*Samples* is the number of different calculations. *True hypotheses* is the number of samples in
which all hypotheses are true, so that the conclusion was tested. *Largest number* is the largest
variable in these samples. The last column names the engine functions that must agree.

### `StudioV5Arith.antt`

| Theorem | Samples | True hypotheses | Largest number | Engine |
|---|---:|---:|---:|---|
| `div_lower` | 32,855 | 5,443 | 877,135,419,366,882,924 | — |
| `div_upper` | 32,855 | 30,377 | 1,082,297,787,310 | — |
| `div_up_covers` | 32,945 | 32,768 | 1,094,935,972,582 | — |
| `div_up_least` | 32,855 | 29,584 | 1,094,063,096,839 | — |
| `div_up_le_self` | 32,945 | 32,768 | 1,084,918,752,172 | — |
| `div_mul_le` | 32,945 | 32,768 | 1,084,548,311,778 | — |
| `div_mono` | 32,855 | 17,910 | 1,054,217,484,977 | — |
| `div_exact` | 32,855 | 17,439 | 1,098,442,168,774 | — |
| `round_div_same` | 32,945 | 32,768 | 1,098,032,928,445 | — |
| `round_div_error` | 32,945 | 32,768 | 1,081,161,341,276 | — |
| `clamp_keeps_value` | 32,855 | 8,476 | 1,084,754,728,175 | `rt_core::geom::clamp_u32` |
| `clamp_idempotent` | 32,855 | 18,416 | 1,091,816,501,533 | `rt_core::geom::clamp_u32` |
| `clamp_keeps_order` | 31,817 | 18,539 | 1,087,566,004,391 | `rt_core::geom::clamp_u32` |

### `StudioV5Raster.antt`

| Theorem | Samples | True hypotheses | Largest number | Engine |
|---|---:|---:|---:|---|
| `tile_count_256` | 33,008 | 33,006 | 1,085,208,750,117 | `rt_core::geom::tiles_needed` |
| `tile_exists` | 32,855 | 16,968 | 1,051,207,377,123 | `rt_core::geom::tile_of_pixel`, `rt_core::geom::tiles_needed` |
| `tile_contains_pixel` | 32,855 | 16,968 | 1,097,555,709,133 | `rt_core::geom::tile_of_pixel` |
| `tile_is_unique` | 31,817 | 3,954 | 876,338,766,605,830,667 | `rt_core::geom::tile_of_pixel` |
| `tile_not_empty` | 32,855 | 5,294 | 881,180,083,769,531,358 | `rt_core::geom::tiles_needed` |
| `tile_size_limit` | 32,855 | 32,855 | 1,091,397,133,139 | — |
| `tiles_touch` | 32,855 | 4,385 | 1,014,846,417,375,470,881 | `rt_core::geom::tiles_needed` |
| `last_tile_ends_at_edge` | 32,945 | 32,593 | 1,085,882,978,514 | `rt_core::geom::tiles_needed` |
| `region_tiles_cover` | 31,817 | 11,796 | 1,084,448,417,763 | `rt_core::geom::tile_of_pixel` |
| `pixel_index_one_to_one` | 20,831 | 3,171 | 1,090,151,883,675,834,981 | `rt_core::raster::rgba_index` |
| `region_index_in_bounds` | 16,122 | 3,085 | 1,725,396,914,646 | `rt_core::raster::Surface::crop` |
| `rows_are_separate` | 27,583 | 5,664 | 1,098,056,996,560 | `rt_core::raster::rgba_index` |
| `meet_is_inside` | 31,817 | 18,684 | 1,091,781,285,163 | `rt_core::geom::intersect_rect` |
| `meet_is_symmetric` | 31,817 | 31,817 | 1,092,987,852,260 | `rt_core::geom::intersect_rect` |
| `meet_covers_common` | 20,831 | 5,094 | 1,085,182,897,237 | `rt_core::geom::intersect_rect` |
| `center_anchor_inside` | 32,945 | 18,061 | 1,082,828,810,827 | `rt_core::geom::canvas_resize_offset` |
| `center_anchor_margins` | 32,945 | 18,061 | 1,078,141,984,414 | `rt_core::geom::canvas_resize_offset` |
| `export_100_keeps_size` | 33,010 | 33,007 | 32,768 | `session::StudioSession::encode_document` |
| `export_200_has_no_limit` | 33,185 | 33,037 | 16,384 | `session::StudioSession::encode_document` |

### `StudioV5Color.antt`

| Theorem | Samples | True hypotheses | Largest number | Engine |
|---|---:|---:|---:|---|
| `mix_weights_limit` | 33,791 | 33,007 | 255 | `studio5::edit::mix` |
| `mix_sum_fits_u32` | 46,202 | 32,361 | 65,025 | `studio5::edit::mix` |
| `mix_upper` | 20,831 | 10,170 | 1,080,213,283,361 | `studio5::edit::mix` |
| `mix_lower` | 20,831 | 10,170 | 1,085,345,626,551 | `studio5::edit::mix` |
| `mix_fits_u8` | 33,962 | 33,120 | 1,079,379,778,661 | `studio5::edit::mix` |
| `mix_equal_colors` | 32,855 | 32,820 | 1,098,273,251,525 | `studio5::edit::mix` |
| `mix_only_first` | 31,817 | 5,076 | 1,075,447,233,382 | `studio5::edit::mix` |
| `mix_only_second` | 31,817 | 5,076 | 1,085,777,253,672 | `studio5::edit::mix` |
| `mix_at_0` | 33,962 | 31,422 | 1,086,401,741,897 | `studio5::edit::mix` |
| `mix_at_255` | 33,962 | 31,422 | 1,094,985,863,056 | `studio5::edit::mix` |
| `lerp_upper` | 41,561 | 17,112 | 1,090,537,822,288 | `rt_core::color::lerp_u8` |
| `lerp_lower` | 41,561 | 17,112 | 1,093,817,848,811 | `rt_core::color::lerp_u8` |
| `screen_stays_above_zero` | 33,029 | 33,029 | 1,064,948,433,468 | `rt_core::color::blend_channel` |
| `hard_light_stays_above_zero` | 33,073 | 10,857 | 1,072,619,575,325 | `rt_core::color::blend_channel` |
| `hard_light_dark_fits_u8` | 33,050 | 25,204 | 255 | `rt_core::color::blend_channel` |
| `exclusion_stays_above_zero` | 33,029 | 33,010 | 255 | `rt_core::color::blend_channel` |
| `exclusion_fits_u8` | 33,029 | 33,010 | 255 | `rt_core::color::blend_channel` |
| `soft_light_base_goes_below_zero` | 33,013 | 3,073 | 63 | — |
| `soft_light_dark_stays_above_zero` | 33,016 | 3,073 | 63 | — |
| `soft_light_curve_limit` | 33,022 | 3,073 | 63 | — |
| `posterize_needs_no_limit` | 32,993 | 32,619 | 985,961,143,888 | `rt_core::algo::apply_posterize_ch` |
| `stretch_needs_no_limit` | 33,134 | 8,502 | 1,097,392,452,600 | `rt_core::retouch::stretch_channel_u8` |
| `stretch_black` | 32,978 | 17,899 | 1,055,791,652,581 | `rt_core::retouch::stretch_channel_u8` |
| `stretch_white` | 32,978 | 17,899 | 1,081,137,826,053 | `rt_core::retouch::stretch_channel_u8` |
| `soft_light_curve_above_input` | 33,019 | 3,073 | 63 | — |
| `soft_light_product_fits_u32` | 36,887 | 33,943 | 1,088,181,975,672 | — |
| `soft_light_bright_fits_u8` | 34,988 | 4,153 | 65,025 | — |
| `soft_light_removed_fits` | 33,098 | 33,098 | 1,094,995,009,449 | — |
| `cube_table_limit` | 33,010 | 3,263 | 256 | — |

### `StudioV5History.antt`

| Theorem | Samples | True hypotheses | Largest number | Engine |
|---|---:|---:|---:|---|
| `undo_limit` | 32,945 | 32,945 | 1,093,986,002,022 | `session::StudioSession::push_history`, `rt_core::engine::HistoryStack::push_snapshot` |
| `undo_push_length` | 32,945 | 32,945 | 1,078,288,600,861 | `session::StudioSession::push_history`, `rt_core::engine::HistoryStack::push_snapshot` |
| `undo_newest_is_last` | 32,945 | 32,768 | 1,096,529,979,830 | `session::StudioSession::push_history`, `rt_core::engine::HistoryStack::push_snapshot` |
| `undo_full_push_moves` | 32,855 | 18,416 | 1,090,315,879,495 | `session::StudioSession::push_history`, `rt_core::engine::HistoryStack::push_snapshot` |
| `undo_push_keeps` | 32,855 | 17,439 | 1,097,126,817,525 | `session::StudioSession::push_history`, `rt_core::engine::HistoryStack::push_snapshot` |
| `undo_keeps_order` | 31,817 | 16,278 | 1,092,861,425,009 | `session::StudioSession::push_history`, `rt_core::engine::HistoryStack::push_snapshot` |
| `undo_has_newest` | 32,855 | 12,469 | 1,097,611,448,316 | `session::StudioSession::push_history`, `rt_core::engine::HistoryStack::push_snapshot` |
| `undo_has_only_newest` | 32,855 | 12,469 | 1,097,043,849,804 | `session::StudioSession::push_history`, `rt_core::engine::HistoryStack::push_snapshot` |
| `jump_reaches_target` | 32,855 | 27,885 | 1,063,113,506,597 | `session::StudioSession::jump_to_history` |
| `jump_keeps_all_states` | 32,855 | 27,885 | 1,083,656,208,474 | `session::StudioSession::jump_to_history` |
| `labels_after_push` | 32,855 | 18,381 | 1,075,427,847,485 | `session::StudioSession::push_history` |
| `layer_insert_keeps_rule` | 32,945 | 18,061 | 1,096,351,627,817 | `rt_core::doc::Document::add_layer` |
| `layer_ids_increase` | 32,855 | 17,439 | 1,092,278,536,108 | `rt_core::doc::Document::add_layer` |
| `load_keeps_ids_free` | 32,945 | 32,945 | 1,082,943,454,101 | `rt_core::format::decode_rcraft` |
| `path_component_source` | 32,855 | 27,379 | 1,064,051,343,294 | `io_policy::IoPolicy::resolve_write`, `io_policy::IoPolicy::resolve_read` |
| `path_pop_below_root` | 32,945 | 17,884 | 1,091,440,116,459 | `io_policy::IoPolicy::resolve_write`, `io_policy::IoPolicy::resolve_read` |
| `path_pop_at_root` | 33,004 | 33,002 | 1,076,451,909,585 | `io_policy::IoPolicy::resolve_write`, `io_policy::IoPolicy::resolve_read` |
| `path_balance` | 32,855 | 18,416 | 1,094,764,438,435 | `io_policy::IoPolicy::resolve_write`, `io_policy::IoPolicy::resolve_read` |
| `budget_decreases` | 32,945 | 17,884 | 1,099,299,475,932 | `studio5::shader` (other branch) |
| `budget_limits_steps` | 32,855 | 5,443 | 1,027,362,722,900,107,261 | `studio5::shader` (other branch) |
| `budget_for_image` | 31,817 | 18,539 | 1,082,980,065,098 | `studio5::shader` (other branch) |
| `load_id_stays_below_limit` | 32,855 | 12,940 | 1,083,569,380,191 | — |
| `repaired_id_is_new` | 31,817 | 9,120 | 1,078,016,865,013 | — |
| `repaired_ids_leave_room` | 33,185 | 33,001 | 4,293,918,719 | — |

### `StudioV5Time.antt`

| Theorem | Samples | True hypotheses | Largest number | Engine |
|---|---:|---:|---:|---|
| `frame_round_trip` | 32,855 | 17,439 | 1,087,104,042,093 | `studio5::motion::time::FrameRate::frame_start` (other branch), `studio5::motion::time::FrameRate::frame_at` (other branch) |
| `frame_start_is_first` | 32,855 | 16,968 | 1,092,310,038,672 | `studio5::motion::time::FrameRate::frame_start` (other branch), `studio5::motion::time::FrameRate::frame_at` (other branch) |
| `frame_start_has_no_drift` | 32,855 | 31,878 | 1,078,675,343,425 | `studio5::motion::time::FrameRate::frame_start` (other branch) |
| `frame_start_keeps_order` | 31,817 | 17,316 | 1,077,523,667,565 | `studio5::motion::time::FrameRate::frame_start` (other branch) |
| `frame_durations_add` | 32,855 | 31,878 | 1,087,282,886,441 | `studio5::motion::time::FrameRate::frame_start` (other branch) |
| `ntsc_ticks_are_exact` | 33,014 | 33,014 | 1,090,400,204,472 | `studio5::motion::time::FrameRate::frame_start` (other branch) |
| `film_ticks_are_exact` | 33,014 | 33,014 | 935,353,798,669 | `studio5::motion::time::FrameRate::frame_start` (other branch) |
| `df_label_tens` | 33,016 | 33,016 | 1,061,752,844,661 | `studio5::motion::time::FrameRate::timecode` (other branch) |
| `df_label_minutes` | 33,018 | 33,018 | 1,092,526,845,250 | `studio5::motion::time::FrameRate::timecode` (other branch) |
| `df_round_trip` | 33,018 | 33,018 | 1,063,850,175,257 | `studio5::motion::time::FrameRate::timecode` (other branch), `studio5::motion::time::FrameRate::parse_timecode` (other branch) |
| `df_label_is_valid` | 33,018 | 3,008 | 17,983 | `studio5::motion::time::FrameRate::timecode` (other branch) |
| `df_label_increases` | 33,013 | 33,013 | 1,095,862,754,740 | `studio5::motion::time::FrameRate::timecode` (other branch) |
| `df_inverse_in_minute` | 33,018 | 32,978 | 1,078,758,865,916 | `studio5::motion::time::FrameRate::timecode` (other branch), `studio5::motion::time::FrameRate::parse_timecode` (other branch) |
| `df_inverse_in_tenth` | 33,018 | 6,612 | 806,420,719,508 | `studio5::motion::time::FrameRate::timecode` (other branch), `studio5::motion::time::FrameRate::parse_timecode` (other branch) |
| `df_one_hour` | 1 | 1 | 0 | `studio5::motion::time::FrameRate::timecode` (other branch) |
| `df_one_day` | 1 | 1 | 0 | `studio5::motion::time::FrameRate::timecode` (other branch) |
| `df_error_of_one_day` | 1 | 1 | 0 | — |
| `df60_round_trip` | 33,021 | 33,021 | 1,090,250,540,549 | `studio5::motion::time::FrameRate::timecode` (other branch), `studio5::motion::time::FrameRate::parse_timecode` (other branch) |
| `df60_label_is_valid` | 33,021 | 3,010 | 35,965 | `studio5::motion::time::FrameRate::timecode` (other branch) |
| `clock_round_trip` | 33,010 | 33,010 | 1,070,605,539,012 | `studio5::motion::time::FrameRate::timecode` (other branch) |
| `apng_starts_at_zero` | 1 | 1 | 0 | `studio5::motion::codec::anim::Encoder::finish` (other branch) |
| `apng_data_follows_control` | 33,004 | 33,002 | 1,090,588,673,454 | `studio5::motion::codec::anim::Encoder::finish` (other branch) |
| `apng_control_follows_data` | 33,004 | 33,004 | 1,064,190,417,982 | `studio5::motion::codec::anim::Encoder::finish` (other branch) |
| `apng_number_count` | 33,004 | 33,002 | 1,092,505,822,048 | `studio5::motion::codec::anim::Encoder::finish` (other branch) |

### `StudioV5Format.antt`

| Theorem | Samples | True hypotheses | Largest number | Engine |
|---|---:|---:|---:|---|
| `chunk_ends_inside` | 31,817 | 4,855 | 1,546,721,739,191 | `studio5::project::container::read_trailer` (other branch) |
| `chunk_check_is_exact` | 31,817 | 4,855 | 1,796,176,620,380 | `studio5::project::container::read_trailer` (other branch) |
| `chunk_walk_advances` | 32,855 | 31,878 | 1,097,967,313,164 | `studio5::project::container::read_trailer` (other branch) |
| `chunk_count_limit` | 32,855 | 5,443 | 530,883,873,415,611,091 | `studio5::project::container::read_trailer` (other branch) |
| `png_data_fits` | 33,218 | 33,010 | 16,384 | `rt_core::format::encode_png_rgba` |
| `dib_stride_fits` | 33,013 | 33,013 | 1,091,273,977,532 | `rt_core::format::bmp_row_stride` |
| `dib_stride_is_least` | 33,013 | 33,013 | 1,050,582,831,781 | `rt_core::format::bmp_row_stride` |
| `dib_stride_24` | 33,013 | 33,013 | 1,095,939,975,282 | `rt_core::format::bmp_row_stride` |
| `bmp_size_fits_u32` | 33,413 | 33,253 | 16,384 | `rt_core::format::encode_bmp24` |
| `packed_row_fits` | 33,008 | 33,008 | 1,058,755,613,943 | `studio5::psd::codec::row_bytes` (other branch) |
| `pad4_range` | 33,006 | 33,006 | 1,095,213,031,683 | `rt_core::psd::encode_psd` |
| `packbits_full_packet` | 33,009 | 33,009 | 1,058,451,020,706 | `rt_core::psd::packbits_encode_row` |
| `packbits_packet_and_run` | 33,520 | 30,340 | 1,096,169,164,585 | `rt_core::psd::packbits_encode_row` |
| `packbits_last_packet` | 33,008 | 33,006 | 1,098,203,551,743 | `rt_core::psd::packbits_encode_row` |
| `packbits_run` | 33,010 | 32,464 | 1,078,666,975,977 | `rt_core::psd::packbits_encode_row` |
| `packbits_fits_u16` | 33,014 | 33,010 | 65,026 | `rt_core::psd::packbits_encode_row` |
| `packbits_u16_limit_is_exact` | 1 | 1 | 0 | `studio5::psd::codec::encode_with_code` (other branch) |
| `psd_channel_fits_u32` | 33,098 | 32,983 | 65,535 | `rt_core::psd::encode_psd` |
| `psb_needs_u64` | 1 | 1 | 0 | `studio5::psd::bytes` (other branch) |
| `wav_frames_round_trip` | 32,945 | 32,768 | 1,091,051,930,823 | `studio5::motion::audio::write_wav` (other branch) |
| `wav_padding_is_even` | 33,004 | 33,004 | 1,073,992,522,507 | `studio5::motion::audio::write_wav` (other branch) |
| `wav_size_fits_u32` | 33,098 | 9,801 | 4,294,967,256 | `studio5::motion::audio::write_wav` (other branch) |
| `wav_limit_is_exact` | 1 | 1 | 0 | `studio5::motion::audio::write_wav` (other branch) |
| `zip_file_adds` | 27,583 | 27,583 | 1,093,279,646,240 | `studio5::zip::write` |
| `zip_end_is_found` | 33,125 | 14,532 | 1,096,687,641,058 | `studio5::zip::read` |
| `zip_end_is_inside` | 32,993 | 14,479 | 1,093,835,036,371 | `studio5::zip::read` |
| `ipp_attribute_ends_inside` | 33,962 | 3,335 | 1,101,154,047,222 | `studio5::print::ipp::Message::decode` (other branch) |
| `ipp_walk_advances` | 33,134 | 33,134 | 1,098,260,355,056 | `studio5::print::ipp::Message::decode` (other branch) |

### `StudioV5Print.antt`

| Theorem | Samples | True hypotheses | Largest number | Engine |
|---|---:|---:|---:|---|
| `pages_reach_end` | 32,855 | 31,878 | 1,081,780,104,930 | `studio5::print::layout::tiles` (other branch) |
| `page_count_is_least` | 31,817 | 27,981 | 1,081,560,804,081 | `studio5::print::layout::tiles` (other branch) |
| `page_count_is_positive` | 32,855 | 16,968 | 1,075,909,990,640 | `studio5::print::layout::tiles` (other branch) |
| `last_page_is_needed` | 32,855 | 16,968 | 1,098,610,158,392 | `studio5::print::layout::tiles` (other branch) |
| `point_has_a_page` | 32,855 | 29,435 | 1,060,607,290,382 | `studio5::print::layout::tiles` (other branch) |
| `rest_is_on_last_page` | 31,817 | 8,901 | 1,078,936,939,005 | `studio5::print::layout::tiles` (other branch) |
| `neighbor_pages_share` | 32,855 | 32,855 | 1,014,788,855,195 | `studio5::print::layout::tiles` (other branch) |
