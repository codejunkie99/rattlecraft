// Times the operations of the RattleCraft benchmark in Adobe Photoshop.
//
// 1. Write the document: cargo run --release --example bench -- --write bench.psd
// 2. In Photoshop, select File > Scripts > Browse, and then this file.
// 3. Select bench.psd. The script changes only copies in memory and files in the temporary folder.
//
// The result is the file bench-photoshop.json beside bench.psd. docs/BENCHMARK.md has all steps.
// The language is ExtendScript, which has the rules of an old JavaScript (ECMAScript 3).

(function () {
    var REPEATS = 5;
    // A slow case stops after this time, as in the benchmark of RattleCraft.
    var CASE_LIMIT = 5000;
    var input = File.openDialog("Select the file bench.psd");
    if (!input) {
        return;
    }
    var units = app.preferences.rulerUnits;
    var dialogs = app.displayDialogs;
    app.preferences.rulerUnits = Units.PIXELS;
    app.displayDialogs = DialogModes.NO;

    var cases = [];
    var psd = new File(Folder.temp + "/rattlecraft-bench.psd");
    var png = new File(Folder.temp + "/rattlecraft-bench.png");

    function now() {
        return new Date().getTime();
    }

    // Runs `work` some times. `prepare` and `clean` do not count.
    function measure(name, work, clean, prepare) {
        var times = [];
        var first = now();
        while (times.length < REPEATS) {
            if (prepare) {
                prepare();
            }
            var start = now();
            work();
            times.push(now() - start);
            if (clean) {
                clean();
            }
            if (now() - first > CASE_LIMIT) {
                break;
            }
        }
        times.sort(function (a, b) {
            return a - b;
        });
        cases.push({ name: name, median: times[Math.floor(times.length / 2)], min: times[0], runs: times.length });
    }

    function quoted(text) {
        return '"' + String(text).replace(/\\/g, "\\\\").replace(/"/g, '\\"').replace(/[\r\n]+/g, " ") + '"';
    }

    function report(width, height, layers) {
        var lines = [];
        for (var i = 0; i < cases.length; i++) {
            var c = cases[i];
            lines.push("    {" + '"name": ' + quoted(c.name) + ', "medianMs": ' + c.median + ', "minMs": ' + c.min + ', "runs": ' + c.runs + "}");
        }
        return (
            "{\n" +
            '  "program": ' + quoted("Photoshop " + app.version) + ",\n" +
            '  "system": ' + quoted($.os) + ",\n" +
            '  "width": ' + width + ",\n" +
            '  "height": ' + height + ",\n" +
            '  "layers": ' + layers + ",\n" +
            '  "cases": [\n' + lines.join(",\n") + "\n  ]\n}\n"
        );
    }

    var doc = null;
    try {
        doc = app.open(input);
        var width = Math.round(doc.width.as("px"));
        var height = Math.round(doc.height.as("px"));
        var layer = doc.artLayers.getByName("Layer 1");
        doc.activeLayer = layer;
        var before = doc.activeHistoryState;
        var back = function () {
            doc.activeHistoryState = before;
            doc.activeLayer = doc.artLayers.getByName("Layer 1");
        };

        measure("Gaussian blur, radius 20", function () {
            doc.activeLayer.applyGaussianBlur(20);
        }, back);
        measure("Unsharp mask, radius 2", function () {
            doc.activeLayer.applyUnSharpMask(100, 2, 0);
        }, back);
        measure("Image size to 50 %", function () {
            doc.resizeImage(new UnitValue(width / 2, "px"), new UnitValue(height / 2, "px"), null, ResampleMethod.BICUBICAUTOMATIC);
        }, back);
        measure("Flatten image", function () {
            doc.flatten();
        }, back);

        doc.activeLayer.applyGaussianBlur(3);
        var after = doc.activeHistoryState;
        measure("Undo of a filter", function () {
            doc.activeHistoryState = before;
        }, function () {
            doc.activeHistoryState = after;
        });
        measure("Redo of a filter", function () {
            doc.activeHistoryState = after;
        }, null, function () {
            doc.activeHistoryState = before;
        });
        back();

        measure("PSD save", function () {
            doc.saveAs(psd, new PhotoshopSaveOptions(), true, Extension.LOWERCASE);
        });
        // Without this value, Photoshop writes a PNG file without compression.
        var options = new PNGSaveOptions();
        options.compression = 6;
        measure("PNG export", function () {
            doc.saveAs(png, options, true, Extension.LOWERCASE);
        });
        var copy = null;
        measure("PSD open", function () {
            copy = app.open(psd);
        }, function () {
            copy.close(SaveOptions.DONOTSAVECHANGES);
            app.activeDocument = doc;
        });

        var out = new File(input.path + "/bench-photoshop.json");
        out.encoding = "UTF-8";
        if (!out.open("w")) {
            throw new Error("Cannot write " + out.fsName);
        }
        out.write(report(width, height, 20));
        out.close();
        alert("The result is in " + out.fsName);
    } catch (e) {
        alert("The benchmark stopped: " + e.message);
    } finally {
        if (doc) {
            doc.close(SaveOptions.DONOTSAVECHANGES);
        }
        if (psd.exists) {
            psd.remove();
        }
        if (png.exists) {
            png.remove();
        }
        app.preferences.rulerUnits = units;
        app.displayDialogs = dialogs;
    }
})();
