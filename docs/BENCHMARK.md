# Speed, and a comparison with Photoshop

The program `rust-engine/examples/bench.rs` measures the speed of the engine. The document has 3840 x 2160 pixels and 20 layers:
13 pictures, 3 groups and 4 adjustment layers, with masks, clipped layers and layer styles.

## Compare with Photoshop on your computer

Nobody ran this comparison yet, because Photoshop does not run on Linux. The script for Photoshop ran only with stand-in objects
in Node.js.

1. Write the document as a PSD file:

   ```bash
   cargo run --release --manifest-path rust-engine/Cargo.toml --example bench -- --write bench.psd
   ```

2. Measure RattleCraft:

   ```bash
   cargo run --release --manifest-path rust-engine/Cargo.toml --example bench -- --json > rattlecraft.json
   ```

3. Start Photoshop. Select **File > Scripts > Browse**, then `tools/benchmark/photoshop.jsx`, then `bench.psd`. The script writes
   `bench-photoshop.json` beside `bench.psd`.

4. Compare the results:

   ```bash
   python3 tools/benchmark/compare.py rattlecraft.json bench-photoshop.json
   ```

Rules for a correct comparison:

- Use the same computer for both programs, and close all other programs.
- Start Photoshop some minutes before the measurement, so that it completes its own start.
- Each time is the median of 5 runs. A case stops after 5 seconds, so a slow case can have fewer runs.

These cases exist in both programs, with the same document and the same values:

| Case | RattleCraft | Photoshop |
|---|---|---|
| Gaussian blur, radius 20 | `filter.blur.gaussianBlur` on "Layer 1" | `applyGaussianBlur(20)` on "Layer 1" |
| Unsharp mask, 100 %, radius 2 | `filter.sharpen.unsharpMask` | `applyUnSharpMask(100, 2, 0)` |
| Image size to 50 % | `image.imageSize`, automatic method | `resizeImage`, automatic bicubic method |
| Flatten image | `layer.flattenImage` | `flatten()` |
| Undo and redo of a filter | `undo()`, `redo()` | `activeHistoryState` |
| PSD save, PNG export, PSD open | Encode or decode, and the file on the disk | `saveAs` as a copy, `open` |

Photoshop does not tell when it draws the picture. It can delay the calculation of the picture until it draws, and it can use the
graphics processor. RattleCraft calculates on the processor. So the cases "Composite" and "Brush stroke" have no partner.

## Results of RattleCraft

Measured three times on 22 December 2026 with the release build, on a virtual computer without other work: Intel Xeon with
2.10 GHz, 4 threads, 16 GB memory, no graphics processor. The document has 3840 x 2160 pixels and 20 layers. Its PSD file
has 234,400,525 bytes. This computer shares its processor with other virtual computers, so the times change from one measurement to
the next.

| Case | Middle of the three results (ms) | Range (ms) |
|---|---:|---:|
| Composite, empty cache | 800 | 771 to 859 |
| Composite after a change of 20 x 20 pixels | 65 | 55 to 67 |
| Composite of 256 x 256 pixels, empty cache | 21 | 20 to 21 |
| Composite with 16 bits per channel, empty cache | 1,695 | 1,632 to 1,735 |
| Brush stroke, 200 points, size 100 | 53 | 51 to 54 |
| Gaussian blur, radius 20 | 424 | 420 to 455 |
| Unsharp mask, radius 2 | 616 | 556 to 646 |
| Image size to 50 % | 512 | 470 to 574 |
| Flatten image | 335 | 317 to 355 |
| Undo of a filter | 30 | 24 to 32 |
| Redo of a filter | 28 | 23 to 30 |
| Project save | 196 | 194 to 212 |
| Project open | 170 | 154 to 181 |
| PSD save | 1,692 | 1,610 to 1,724 |
| PNG export | 900 | 874 to 916 |
| PSD open | 571 | 528 to 1,107 |

"Composite" draws all layers. "Empty cache" means that no part of the picture is ready. After a small change, the compositor
draws only the changed parts again. The times to open and to save include the file on the disk.
