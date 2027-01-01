# VIUI · Community Mod Portal Submission (v0.4.0)

## 1. Mod title (in English)

VIUI — PC-Native UI Framework & Luau Theme Engine

## 2. Co-author (optional)

Leave blank.

## 3. Category

UI / HUD / Interface (or Scripts / Tools).

## 4. Mod description

```text
PLATFORM NOTICE: LINUX x86_64 ONLY (PengVIn native .so). There is currently no Windows build — this mod requires Linux x86_64 with PengVIn.

VIUI is a standalone PC-native UI framework and hot-reloadable Luau theme engine for PengVIn. It replaces controller-first screens with clean mouse-and-keyboard interfaces out of the box and lets creators redesign any HUD widget, wheel, radio deck, or full-screen menu in hot-reloadable Luau with zero C++ or reverse engineering.

WHAT'S NEW IN v0.4.0
• In-Vehicle X-Menu (HUD_QUICK_SELECT) Fixes: Resolves the owning FocusController on the carousel viewport, switches to top-level navigation with logical publication-index tracking across wrapped icons, eliminates duplicate tab/center events, and adds mod.viui.vehicle_menu diag.
• Radio Library & Custom Playlists: Adds radio_library.toml, PlaylistController, F10 favorites and playlists tabs, in-car Radio tab toggle, favorite_radio_song, and IS_RADIO_RETUNING guarding with auto power-on.
• Direct Keyboard Keypad Input: Type 0-9, numpad digits, Backspace, and C to clear directly on in-world keypads with a borderless controls legend centered beside the 3D keypad.
• Portable Core & viui-sdk Interop: Refactors viui-core behind HostBackend with hardened event-bus caps (32 KiB), STATE_SCHEMA_VERSION = 1, and viui:focus_changed handoff for companion cursor mods like Menu Mouse.
• UI & Stability Fixes: Fixes STREAM_RELEASE ABI return handling (no blank pause screen on Save Game Esc exit), routes the Game subdrawer natively, redesigns the Money HUD widget, drives continuous Photo Studio sliders via SET_CONTROL_VALUE_NEXT_FRAME, fixes PengVIn options scrolling, and cleans up unit-test temp directories.

COMPANION ADDON PACKS (requires = ["viui"])
• VIUI Pack — Ink & Blade (v0.4.0): https://github.com/mraerozz/viui-pack-ink-blade
• VIUI Pack — Survival Cross (v0.3.0): https://github.com/mraerozz/viui-pack-survival-cross
• Starter Template & Luau Cookbook: https://github.com/mraerozz/viui/blob/main/docs/LUAU_COOKBOOK.md

CONTROLS
• Shift+F8 — Open or close the live HUD Layout & Theme Editor.
• Shift+F9 — Toggle the Vehicle Control Panel.
• F10 — Toggle the PC Radio Interface (Stations / Favorites / Playlists).
• Shift+F10 — Toggle the PC Weapon Hotbar.
• Tab — Tap to draw/holster; hold for the Weapon/Item Wheel (R switches tabs, mouse hover/click selects and activates, scroll cycles).
• Esc — Open Pause, go back, or close active menu.
• Q / E — Change tabs or radio stations.
• X — Open in-vehicle Quick Select (tabs, carousel clicks, wheel scroll, favorite song).
• 0-9 / Numpad / Backspace / C — Direct keyboard input on in-world keypads.
```

## 5. Requires one of these mods to work?

Leave unchecked. VIUI is a standalone PengVIn mod.

## 6. Installation instructions

```text
1. Use Linux x86_64 with PengVIn installed.
2. Open viui-v0.4.0-linux-x86_64.zip and extract the inner viui/ folder into ~/.local/share/PengVIn/mods/.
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

0.4.0

## 9. Your mod

Upload `dist/viui-v0.4.0-linux-x86_64.zip` built by `VIUI_VERSION=v0.4.0 ./scripts/package_release.sh`.

## 10. GitHub repository

https://github.com/mraerozz/viui
