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

@BENCH@
