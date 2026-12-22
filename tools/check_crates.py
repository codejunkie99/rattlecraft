#!/usr/bin/env python3
"""Compare crates.txt, BUILD.bazel and tools/rattle_to_rust.py with the folder crates/.

The script needs only the standard library. It prints each difference and then stops with
exit code 1.
"""

import ast
import os
import re
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
# These crates come from Rattle. The Bazel rules add them without an entry.
RATTLE_CRATES = {"core", "global", "alloc", "bump"}
# These crates use Linux system calls, so the Rust engine does not contain them.
NOT_IN_ENGINE = {"os", "cli"}


def read(*parts):
    with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
        return f.read()


def crate_list():
    """The entries of crates.txt: name -> (path, dependencies)."""
    rows = [line.split() for line in read("crates.txt").splitlines() if line.strip()]
    return {name: (path, deps) for name, path, *deps in rows}


def bazel_targets():
    """The targets of BUILD.bazel. This file uses only syntax that Python has too."""
    targets = {}
    for node in ast.parse(read("BUILD.bazel")).body:
        call = node.value
        if call.func.id == "load":
            continue
        values = {k.arg: ast.literal_eval(k.value) for k in call.keywords}
        deps = [d.removeprefix(":") for d in values.get("deps", [])]
        targets[values["name"]] = (call.func.id, values["srcs"], deps)
    return targets


def used_crates(name, names):
    """The crates that the sources of a crate name in a path, for example `geom::Rect`."""
    found = set()
    folder = os.path.join(ROOT, "crates", name, "src")
    for file in sorted(os.listdir(folder)):
        code = re.sub(r"//.*", "", read("crates", name, "src", file))
        code = re.sub(r'"(\\.|[^"\\])*"', '""', code)
        found |= set(re.findall(r"(?<![\w:.])([a-z_]\w*)::", code))
        # A name that the file declares itself is not a crate.
        found -= set(re.findall(r"\bmod\s+(\w+)", code))
    return (found & names) - {name}


def problems():
    listed, targets = crate_list(), bazel_targets()
    crates = {d for d in os.listdir(os.path.join(ROOT, "crates"))
              if os.path.isdir(os.path.join(ROOT, "crates", d))}
    own = [name for name in listed if name not in RATTLE_CRATES]
    for file, names in (("crates.txt", set(own)), ("BUILD.bazel", set(targets))):
        for name in sorted(crates - names):
            yield f"{file} does not list the crate {name}"
        for name in sorted(names - crates):
            yield f"{file} lists {name}, but crates/{name} does not exist"
    before = set()
    for name, (path, deps) in listed.items():
        if os.path.isabs(path):
            yield f"crates.txt has an absolute path for {name}: {path}"
        for dep in deps:
            if dep not in before:
                yield f"crates.txt must list {dep} before {name}"
        before.add(name)
        if name in RATTLE_CRATES or name not in crates:
            continue
        if not os.path.isfile(os.path.join(ROOT, path)):
            yield f"crates.txt has a wrong path for {name}: {path}"
        for dep in sorted(used_crates(name, crates | RATTLE_CRATES) - {"core"} - set(deps)):
            yield f"crates.txt does not have the dependency {dep} of {name}"
        if name in targets:
            kind, sources, bazel_deps = targets[name]
            files = [f"crates/{name}/src/{f}"
                     for f in sorted(os.listdir(os.path.join(ROOT, "crates", name, "src")))]
            if sorted(sources) != files:
                yield f"BUILD.bazel has wrong sources for {name}: {sources}, not {files}"
            if set(bazel_deps) != set(deps) - RATTLE_CRATES:
                yield f"BUILD.bazel and crates.txt have different dependencies for {name}"
            if (kind == "rattle_binary") != path.endswith("main.rt"):
                yield f"BUILD.bazel has the wrong rule for {name}: {kind}"
    sys.path.insert(0, os.path.join(ROOT, "tools"))
    sys.dont_write_bytecode = True
    from rattle_to_rust import CRATES  # pylint: disable=import-outside-toplevel
    for name in sorted((crates - NOT_IN_ENGINE) ^ set(CRATES)):
        yield f"the list in tools/rattle_to_rust.py is wrong for the crate {name}"


def main():
    found = list(problems())
    for text in found:
        print(f"error: {text}", file=sys.stderr)
    if found:
        return 1
    print(f"crates.txt, BUILD.bazel and rattle_to_rust.py agree with {len(bazel_targets())} crates")
    return 0


if __name__ == "__main__":
    sys.exit(main())
