# VIUI Pack — Survival Cross

Minimalist shoulder-anchored cross weapon/item selector and segmented corner HUD addon pack for VIUI.

Requires **VIUI** (`requires = ["viui"]`).

## Install

1. Install and enable **VIUI** first.
2. Place this folder inside `~/.local/share/PengVIn/mods/viui-pack-survival-cross/` with `enabled = true` in `mod.toml`.
3. Select the pack inside VIUI's Pause Command Center, `Shift+F8` HUD Editor, or `mod.viui.pack <id>`.

## Build from source

```bash
cargo build --profile release --locked --manifest-path addons/viui-pack-survival-cross/Cargo.toml
```

Pure Rust (`pengvin-mod` only — zero external crates.io dependencies).
