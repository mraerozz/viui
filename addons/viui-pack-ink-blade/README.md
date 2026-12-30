# VIUI Pack — Ink & Blade

Dark ink-wash and torn-paper Pause, Settings, Help, Save/Load, Alert, and Photo Studio addon pack for VIUI.

Requires **VIUI** (`requires = ["viui"]`).

## Install

1. Install and enable **VIUI** first.
2. Place this folder inside `~/.local/share/PengVIn/mods/viui-pack-ink-blade/` with `enabled = true` in `mod.toml`.
3. Select the pack inside VIUI's Pause Command Center, `Shift+F8` HUD Editor, or `mod.viui.pack <id>`.

## Build from source

```bash
cargo build --profile release --locked --manifest-path addons/viui-pack-ink-blade/Cargo.toml
```

Pure Rust (`pengvin-mod` only — zero external crates.io dependencies).
