#!/usr/bin/env python3
"""Shows two results of the benchmark side by side.

    python3 tools/benchmark/compare.py rattlecraft.json bench-photoshop.json

The first file comes from `cargo run --release --example bench -- --json`, and the second one from
`photoshop.jsx`. Both results must come from the same computer.
"""

import json
import sys


def load(path):
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
    return data, {c["name"]: c for c in data["cases"]}


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__.strip())
    (a, ours), (b, other) = load(sys.argv[1]), load(sys.argv[2])
    if (a["width"], a["height"]) != (b["width"], b["height"]):
        sys.exit(f"The documents have different sizes: {a['width']} x {a['height']} and {b['width']} x {b['height']}")
    names = [a.get("program", "RattleCraft"), b.get("program", "Photoshop")]
    print(f"{a['width']} x {a['height']} pixels, {a['layers']} layers. Median times in milliseconds.\n")
    print(f"| Operation | {names[0]} | {names[1]} | Result |")
    print("|---|---:|---:|---|")
    for name, c in ours.items():
        if name not in other:
            continue
        x, y = c["medianMs"], other[name]["medianMs"]
        if min(x, y) <= 0:
            result = "too fast to compare"
        elif max(x, y) / min(x, y) < 1.05:
            result = "equal"
        else:
            result = f"{names[0] if x < y else names[1]} is {max(x, y) / min(x, y):.1f} times faster"
        print(f"| {name} | {x:.1f} | {y:.1f} | {result} |")
    left = [n for n in ours if n not in other]
    if left:
        print("\nOnly in the first file: " + ", ".join(left) + ".")


if __name__ == "__main__":
    main()
