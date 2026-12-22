#!/usr/bin/env python3
"""
Mechanical Rattle (.rt) -> Native Rust (.rs) transpiler for RattleCraft.
Generates 1:1 native Rust modules directly from our pure Rattle crates
(crates/{geom,color,raster,doc,algo,paint,vector,compose,format,engine})
so the core engine has a SINGLE source of truth in Rattle while compiling natively
with `rustc -O3` inside `rust-engine` and our `anomalyco/rune` GPU studio app.

Usage:
  rattle_to_rust.py          write rust-engine/src/rt_core/
  rattle_to_rust.py --check  write nothing, and fail if a file is not the same as its source
"""

import difflib
import os
import re
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
CRATES_IN = os.path.join(ROOT, "crates")
OUT_BASE = os.path.join(ROOT, "rust-engine", "src", "rt_core")

CRATES = [
    "geom",
    "color",
    "raster",
    "doc",
    "algo",
    "retouch",
    "protools",
    "colormode",
    "paint",
    "vector",
    "compose",
    "format",
    "psd",
    "presets",
    "engine",
]


def strip_braced_clause(src: str, keyword: str) -> str:
    """Strip Rattle `requires { ... }` / `ensures { ... }` / `ghost { ... };` blocks."""
    out = []
    i = 0
    n = len(src)
    pat = re.compile(r'(?m)^[ \t]*' + keyword + r'[ \t]*\{')
    while i < n:
        m = pat.search(src, i)
        if not m:
            out.append(src[i:])
            break
        out.append(src[i:m.start()])
        j = m.end()
        depth = 1
        while j < n and depth > 0:
            ch = src[j]
            if ch == '{':
                depth += 1
            elif ch == '}':
                depth -= 1
            j += 1
        while j < n and src[j] in ' \t;':
            j += 1
        if j < n and src[j] == '\n':
            j += 1
        i = j
    return "".join(out)


def transpile_rt(code: str, crate_name: str, is_root: bool) -> str:
    # 1. Remove crate-level Rattle pragmas
    code = re.sub(r'(?m)^[ \t]*#!\[(targets\([^)]*\)|total|never_panics)\][ \t]*\n?', '', code)
    # 2. Remove function-level Rattle contracts
    for kw in ("requires", "ensures", "ghost"):
        code = strip_braced_clause(code, kw)
    # 3. Map Rattle #[derive(Drop)] -> #[derive(Clone, Debug)] and add Debug to Copy types in Rust
    code = re.sub(r'#\[derive\(\s*Drop\s*\)\]', '#[derive(Clone, Debug)]', code)
    code = re.sub(r'#\[derive\(\s*Clone\s*,\s*Copy\s*\)\]', '#[derive(Clone, Copy, Debug, PartialEq, Eq)]', code)
    code = re.sub(r'#\[derive\(([^)]*)\bDrop\s*,\s*([^)]*)\)\]', r'#[derive(\1\2)]', code)
    code = re.sub(r'#\[derive\(([^)]*),\s*\bDrop\s*\)\]', r'#[derive(\1)]', code)
    # 4. Rewrite cross-crate imports into `crate::rt_core::<crate>`
    for dep in CRATES:
        code = re.sub(rf'\buse\s+{dep}::', f'use crate::rt_core::{dep}::', code)
        code = re.sub(rf'(?<![:\w]){dep}::', f'crate::rt_core::{dep}::', code)
    # 5. Rewrite `crate::` inside each sub-crate to `crate::rt_core::<crate_name>::`
    code = re.sub(r'\bcrate::(?!rt_core::)', f'crate::rt_core::{crate_name}::', code)
    # 6. Rewrite `use alloc::vec::Vec;` -> `use std::vec::Vec;`
    code = re.sub(r'\buse\s+alloc::vec::Vec;', 'use std::vec::Vec;', code)
    code = re.sub(r'\balloc::vec::Vec\b', 'std::vec::Vec', code)
    # 7. Map Rattle-specific alloc/slice shims to Rust std
    code = code.replace(".extend_from_bytes(", ".extend_from_slice(")
    code = re.sub(r'\bVec::zeroed\(([^)]+)\)', r'vec![0; \1]', code)
    code = code.replace(
        "use core::slice::{copy_run, fill_bytes};",
        "use crate::rt_core::shims::{copy_run, fill_bytes};",
    )
    code = code.replace("core::slice::fill_bytes(", "crate::rt_core::shims::fill_bytes(")
    code = code.replace("core::slice::copy_run(", "crate::rt_core::shims::copy_run(")
    code = code.replace("core::cmp::", "std::cmp::")
    code = code.replace("use core::", "use std::")
    # 8. Derive Clone/Debug/PartialEq on key enums where helpful via header allow
    header = (
        f"// AUTO-GENERATED from crates/{crate_name} (.rt) by tools/rattle_to_rust.py\n"
        f"#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]\n\n"
        if is_root
        else "// AUTO-GENERATED from Rattle .rt source by tools/rattle_to_rust.py\n\n"
    )
    return header + code


def generate():
    """The complete contents of rt_core: path below OUT_BASE -> text."""
    files = {}
    for crate_name in CRATES:
        src_dir = os.path.join(CRATES_IN, crate_name, "src")
        for fname in sorted(os.listdir(src_dir)):
            if not fname.endswith(".rt"):
                continue
            with open(os.path.join(src_dir, fname), "r", encoding="utf-8") as f:
                raw = f.read()
            out_name = "mod.rs" if fname == "lib.rt" else fname[:-3] + ".rs"
            rs = transpile_rt(raw, crate_name, is_root=(fname == "lib.rt"))
            files[f"{crate_name}/{out_name}"] = rs

    mod_lines = [
        "//! 1:1 Native Rust twin mechanically transpiled from our pure Anthropic Rattle crates.",
        "#![allow(dead_code, unused_imports, unused_variables, unused_mut, unreachable_patterns)]",
        "",
        "pub mod shims {",
        "    #[inline]",
        "    pub fn fill_bytes(dst: &mut [u8], val: u8) {",
        "        dst.fill(val);",
        "    }",
        "",
        "    #[inline]",
        "    pub fn copy_run(buf: &mut [u8], src_start: usize, dst_start: usize, len: usize) {",
        "        if len == 0 {",
        "            return;",
        "        }",
        "        buf.copy_within(src_start..src_start + len, dst_start);",
        "    }",
        "}",
        "",
    ]
    for c in CRATES:
        mod_lines.append(f"pub mod {c};")
    mod_lines.append("")
    files["mod.rs"] = "\n".join(mod_lines)
    return files


def present_files():
    """The paths of all files in rt_core."""
    found = []
    for folder, _, names in os.walk(OUT_BASE):
        for name in names:
            found.append(os.path.relpath(os.path.join(folder, name), OUT_BASE).replace(os.sep, "/"))
    return sorted(found)


def check(files):
    """Compare the files in rt_core with the generated text. Return the number of problems."""
    problems = 0
    for name in sorted(set(present_files()) - set(files)):
        print(f"error: rt_core/{name} has no source in crates/", file=sys.stderr)
        problems += 1
    for name, wanted in sorted(files.items()):
        path = os.path.join(OUT_BASE, name)
        present = ""
        if os.path.isfile(path):
            with open(path, "r", encoding="utf-8") as f:
                present = f.read()
        if present != wanted:
            problems += 1
            print(f"error: rt_core/{name} is not the output of this tool", file=sys.stderr)
            diff = difflib.unified_diff(present.splitlines(), wanted.splitlines(), "present", "generated", lineterm="")
            for line in list(diff)[:20]:
                print(f"  {line}", file=sys.stderr)
    return problems


def main(arguments):
    if arguments not in ([], ["--check"]):
        print("usage: rattle_to_rust.py [--check]", file=sys.stderr)
        return 2
    files = generate()
    if arguments:
        problems = check(files)
        if problems == 0:
            print(f"rust-engine/src/rt_core/ is up to date ({len(files)} files)")
        return min(problems, 1)
    for name, text in files.items():
        path = os.path.join(OUT_BASE, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        # The same line ends on all systems, so the output does not depend on the system.
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        print(f"  rt_core/{name}")
    for name in sorted(set(present_files()) - set(files)):
        print(f"warning: rt_core/{name} has no source in crates/. Delete it", file=sys.stderr)
    print("Generated rust-engine/src/rt_core/ successfully.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
