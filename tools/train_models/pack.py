"""Makes an .rcmodel package from a training folder. Needs Python 3 and NumPy.

usage: pack.py <training folder> <output.rcmodel> <id> <name> <task> <scale> <description>

The weights become 16-bit values. This program does not use the code of the engine, so the
engine test that loads the package also checks the two file formats.
"""
import hashlib
import json
import sys
import zipfile
from pathlib import Path

import numpy as np


def main():
    folder, out, model_id, name, task, scale, description = sys.argv[1:]
    info = json.loads(Path(folder, "graph.json").read_text())
    values = np.fromfile(Path(folder, "weights.bin"), "<f4")
    header, parts, start, used = {}, [], 0, 0
    for p in info["params"]:
        count = int(np.prod(p["shape"]))
        data = values[used:used + count].astype("<f2")
        assert np.isfinite(data).all(), p["name"]
        used += count
        parts.append(data.tobytes())
        header[p["name"]] = {"dtype": "F16", "shape": p["shape"], "data_offsets": [start, start + 2 * count]}
        start += 2 * count
    assert used == len(values)
    text = json.dumps(header, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 8)
    weights = len(text).to_bytes(8, "little") + text + b"".join(parts)
    model = {
        "format": "rcmodel",
        "version": 1,
        "id": model_id,
        "name": name,
        "task": task,
        "scale": int(scale),
        "input": {"channels": "rgb", "noiseLevel": task == "denoise", "range": [0, 1], "colorSpace": "srgb"},
        "output": "image",
        "description": description,
        "author": "RattleCraft",
        "license": "Apache-2.0",
        "weights": {"file": "weights.safetensors", "sha256": hashlib.sha256(weights).hexdigest()},
        "graph": info["graph"],
    }
    Path(out).parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        # A fixed date makes the file the same for the same weights.
        for file, data in [("model.json", json.dumps(model, indent=1).encode()), ("weights.safetensors", weights)]:
            entry = zipfile.ZipInfo(file, (2026, 1, 1, 0, 0, 0))
            entry.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(entry, data)
    print(f"{out}: {used} weights, {Path(out).stat().st_size} bytes")


main()
