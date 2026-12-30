# VIUI · Community Mod Portal Submission (v0.3.0)

## 1. Mod title (in English)

VIUI — PC-Native UI Framework & Luau Theme Engine

## 2. Co-author (optional)

Leave blank.

## 3. Category

UI / HUD / Interface (or Scripts / Tools).

## 4. Mod description

```text
VIUI is a standalone PC-native UI framework and hot-reloadable Luau theme engine for PengVIn. It replaces controller-first screens with clean mouse-and-keyboard interfaces out of the box and lets creators redesign any HUD widget, wheel, radio deck, or full-screen menu in hot-reloadable Luau with zero C++ or reverse engineering.

WHAT'S NEW IN v0.3.0
• Lean Core Framework + Standalone Addon Packs (requires = ["viui"]): Core VIUI ships the redesigned Coastal Wayfinding (editorial) stock UI plus vice-midnight, vice-crimson, vice-amber, and stock presets. Luau theme packs now ship as separate standalone addon mods: VIUI Pack — Ink & Blade (https://github.com/mraerozz/viui-pack-ink-blade) and VIUI Pack — Survival Cross (https://github.com/mraerozz/viui-pack-survival-cross), plus addons/viui-pack-template for modders.
• Per-Meter Dynamic Vitals: HP, ARM, FOC, and STM animate independently beside the minimap with bottom-up compaction — no empty 0% armor bars, no idle focus bars, and zero overlap with vehicle name banners.
• Fixed Weapon Wheel Mouse Selection & Clicks: Authoritative focus tracking, motion-synced hover highlighting, reliable weapon/item/tab clicks, and stronger selection contrast.
• Coastal Wayfinding Redesign: Unified PC-first Pause, Settings, PengVIn options, Save/Load, Help, Alert, Photo Studio, Radio, Vehicle Panel, Hotbar, and live Shift+F8 Studio Editor.

5-MINUTE LUAU MODDING
Copy addons/viui-pack-template to build and share your own standalone UI pack mod with hot-reload on save:
https://github.com/mraerozz/viui/blob/main/docs/LUAU_COOKBOOK.md

CONTROLS
• Shift+F8 — Open or close the live HUD Layout & Theme Editor.
• Shift+F9 — Toggle the Vehicle Control Panel.
• F10 — Toggle the PC Radio Interface.
• Shift+F10 — Toggle the PC Weapon Hotbar.
• Tab — Tap to draw/holster; hold for the Weapon/Item Wheel (R switches tabs, mouse hover/click selects and activates, scroll cycles).
• Esc — Open Pause, go back, or close active menu.
• Q / E — Change tabs or radio stations.
• X — Open in-vehicle Quick Select.
```

## 5. Requires one of these mods to work?

Leave unchecked. VIUI is a standalone PengVIn mod.

## 6. Installation instructions

```text
1. Use Linux x86_64 with PengVIn installed.
2. Open viui-v0.3.0-linux-x86_64.zip and extract the inner viui/ folder into ~/.local/share/PengVIn/mods/.
3. Confirm viui/mod.toml contains enabled = true beside viui/libviui.so.
4. Optionally extract any viui-pack-*.zip addon mod into ~/.local/share/PengVIn/mods/ with enabled = true.
5. Launch the game and press Shift+F8 to open the editor.
```

## 7. Mod images

1. `docs/store/banner.jpg`
2. `docs/screenshots/stock_pause.jpg`
3. `docs/screenshots/stock_settings.jpg`
4. `docs/screenshots/stock_pengvin.jpg`
5. `docs/screenshots/stock_weapon_wheel.jpg`
6. `docs/screenshots/stock_f8_editor.jpg`
7. `docs/screenshots/stock_hud_gameplay.jpg`
8. `docs/screenshots/stock_radio.jpg`
9. `docs/screenshots/stock_vehicle_panel.jpg`
10. `docs/screenshots/stock_weapon_hotbar.jpg`
11. `docs/screenshots/stock_saveload.jpg`
12. `docs/screenshots/stock_help.jpg`
13. `docs/screenshots/stock_photo.jpg`
14. `docs/screenshots/showcase_pause_ink.jpg`

## 8. Version (optional)

0.3.0

## 9. Your mod

Upload `dist/viui-v0.3.0-linux-x86_64.zip` built by `./scripts/package_release.sh --addons`.

## 10. GitHub repository

https://github.com/mraerozz/viui
