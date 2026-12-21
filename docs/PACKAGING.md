# Cross-Platform Packaging Guide

## 1. Engine & CLI (`rust-engine/`)
`rattlecraft-engine` and `rattlecraft-cli` have zero platform-specific unsafe code (`#![forbid(unsafe_code)]`) and build natively on **macOS (Apple Silicon & Intel)**, **Linux**, and **Windows**:

```bash
cargo build --release --manifest-path rust-engine/Cargo.toml
```

## 2. Native GPU UI (`rune-app/`)
`RattleCraft` uses `anomalyco/rune` (Metal backend + standard menus enabled automatically on macOS, Vulkan on Linux/Windows).

Inside this VM, `rune-app/Cargo.toml` uses `/home/antigravity/rune-upstream`. For standalone clones:

```bash
git clone https://github.com/anomalyco/rune.git ../rune-upstream
# Update the two path deps in rune-app/Cargo.toml from /home/antigravity/rune-upstream to ../../rune-upstream
cargo build --release --manifest-path rune-app/Cargo.toml
```

### macOS `.app` Bundle & `.dmg`
```bash
mkdir -p dist/RattleCraft.app/Contents/MacOS dist/RattleCraft.app/Contents/Resources
cp rune-app/target/release/RattleCraft dist/RattleCraft.app/Contents/MacOS/RattleCraft
# Add Contents/Info.plist with CFBundleIdentifier=dev.rattlecraft.studio, then:
hdiutil create -volname RattleCraft -srcfolder dist/RattleCraft.app -ov -format UDZO dist/RattleCraft.dmg
```

### Linux Zero-Libc Stage-0 ELF (`bin/rattle-craft`)
Only `bin/rattle-craft` targets `x86_64-linux` direct syscalls (`crates/os/src/lib.rt`). All desktop app users should run `RattleCraft` / `rattlecraft-cli`.
