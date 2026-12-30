# VIUI · PortWatch Submission (v0.3.0)

## Mod name

VIUI — PC-Native UI Framework & Luau Theme Engine

## Category

UI / HUD (or Script hooks).

## Public Git repository URL

https://github.com/mraerozz/viui

## Ownership verification token

`portwatch-verify-9h94ih9bdkgw`

Stored in `.portwatch` at the repository root.

## Short summary

PC-native UI framework & hot-reloadable Luau theme engine for PengVIn. Live HUD editor, standalone menus, and addon pack SDK.

## Full description

```markdown
# VIUI

**VIUI** is a standalone **PC-native UI framework and hot-reloadable Luau theme engine** for PengVIn — replacing controller-first screens with clean mouse-and-keyboard interfaces and letting creators redesign any HUD widget, wheel, radio deck, or full-screen menu in **hot-reloadable Luau** with zero C++ or reverse engineering.

**What's New in v0.3.0**

- **Lean Core Framework + Standalone Addon Packs (`requires = ["viui"]`):** Core VIUI ships the redesigned Coastal Wayfinding (`editorial`) stock UI plus `vice-midnight`, `vice-crimson`, `vice-amber`, and `stock` presets. Luau theme packs now ship as dedicated standalone addon mods: [VIUI Pack — Ink & Blade](https://github.com/mraerozz/viui-pack-ink-blade) and [VIUI Pack — Survival Cross](https://github.com/mraerozz/viui-pack-survival-cross), plus `addons/viui-pack-template` for modders.
- **Per-Meter Dynamic Vitals:** `HP`, `ARM`, `FOC`, and `STM` animate independently right beside the minimap with bottom-up compaction — no empty 0% armor bars, no idle focus bars, and zero overlap with vehicle name banners.
- **Fixed Weapon Wheel Mouse Selection & Clicks:** Authoritative `FocusController` selection, motion-synced hover highlighting, reliable weapon/item/tab clicks, and stronger monochrome/color selection contrast.
- **Coastal Wayfinding Redesign (Waves 1–4):** Unified PC-first Pause, Settings, PengVIn options, Save/Load, Help, Alert, Photo Studio, Radio, Vehicle Panel, Hotbar, and Studio Editor.

**5-Minute Luau Modding**

Follow the [Luau Cookbook](https://github.com/mraerozz/viui/blob/main/docs/LUAU_COOKBOOK.md) or copy `addons/viui-pack-template` to ship your own UI mod as a standalone `requires = ["viui"]` addon.

# Requirements and installation

1. Use Linux x86_64 with PengVIn.
2. Download the ZIP and checksum from the [v0.3.0 release](https://github.com/mraerozz/viui/releases/tag/v0.3.0). Run `sha256sum -c viui-v0.3.0-linux-x86_64.zip.sha256`.
3. Extract `viui/` into `~/.local/share/PengVIn/mods/` and confirm `enabled = true` in `viui/mod.toml`.
4. Optionally install any `viui-pack-*.zip` addon mod alongside it.
```

## Offsite banner / cover URL

https://raw.githubusercontent.com/mraerozz/viui/main/docs/store/banner.jpg

## Offsite icon URL

https://raw.githubusercontent.com/mraerozz/viui/main/docs/store/icon_256.png

## More gallery image URLs

```
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_pause.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_settings.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_weapon_wheel.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_f8_editor.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_hud_gameplay.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_radio.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_vehicle_panel.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/showcase_pause_ink.jpg
```

## Initial version tag

`v0.3.0`

## Offsite release URL

https://github.com/mraerozz/viui/releases/tag/v0.3.0

## Licence

GPL-3.0-or-later

## Tested / supported ports

PengVIn
