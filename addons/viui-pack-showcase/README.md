# VIUI Pack — All-in-One Showcase

Flagship Luau UI pack addon for VIUI: corner HUD, cross weapon selector, ink-wash menus, and neon car stereo.

Requires **VIUI** (`requires = ["viui"]`).

## Install

1. Install and enable **VIUI** first.
2. Place this folder inside `~/.local/share/PengVIn/mods/viui-pack-showcase/` with `enabled = true` in `mod.toml`.
3. Select the pack inside VIUI's Pause Command Center, `Shift+F8` HUD Editor, or `mod.viui.pack <id>`.

## Build from source

```bash
cargo build --profile release --locked --manifest-path addons/viui-pack-showcase/Cargo.toml
```

Pure Rust (`pengvin-mod` only — zero external crates.io dependencies).
