# VIUI · PortWatch Submission (v0.4.0)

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

PC-native UI framework & hot-reloadable Luau theme engine for PengVIn. Live HUD editor, standalone menus, radio library, keypad input, and addon pack SDK.

## Release changelog (for PortWatch `v0.4.0` release entry)

```markdown
- **Portable Core & `viui-sdk` Interop:** Extracted `viui-core` behind `HostBackend` with hardened event-bus caps (32 KiB), `STATE_SCHEMA_VERSION = 1`, and `viui:focus_changed` handoff for companion cursor mods.
- **In-Vehicle X-Menu (`HUD_QUICK_SELECT`) Fixes:** Resolved the owning `FocusController` on the carousel viewport, switched to top-level navigation with logical publication-index tracking across wrapped icons, eliminated duplicate tab/center events, and added `mod.viui.vehicle_menu diag`.
- **Radio Library & Custom Playlists:** Added `radio_library.toml`, F10 favorites and playlists tabs, in-car Radio tab toggle, `favorite_radio_song`, and `IS_RADIO_RETUNING` guarding with auto power-on.
- **Direct Keyboard Keypad Input:** Added direct `0`–`9`, numpad, `Backspace`, and `C` clear input with a borderless controls legend centered beside the 3D keypad.
- **UI & Stability Fixes:** Fixed `STREAM_RELEASE` ABI return handling (no blank pause screen on Save Game `Esc` exit), routed the `Game` subdrawer natively, redesigned the Money HUD widget, drove continuous Photo Studio sliders via `SET_CONTROL_VALUE_NEXT_FRAME`, fixed PengVIn options scrolling, and cleaned up unit-test temp directories.
```

## Full description

```markdown
# VIUI

**VIUI** is a standalone **PC-native UI framework and hot-reloadable Luau theme engine** for PengVIn — replacing controller-first screens with clean mouse-and-keyboard interfaces and letting creators redesign any HUD widget, wheel, radio deck, or full-screen menu in **hot-reloadable Luau** with zero C++ or reverse engineering.

**What's New in v0.4.0**

- **In-Vehicle X-Menu Fixes:** Viewport-owned `FocusController` resolution and top-level navigation with logical step tracking fix outer-icon jumping, tab switching, center clicks, and wheel scrolling.
- **Radio Library & Playlists:** Manage favorite songs and custom playlists directly from F10 or the in-car Radio tab with `IS_RADIO_RETUNING` guarding.
- **Direct Keyboard Keypad Input:** Type `0`–`9`, numpad digits, `Backspace`, and `C` to clear directly on in-world keypads with a borderless controls legend aligned beside the keypad.
- **Portable Core & `viui-sdk` Interop:** Refactored `viui-core` behind `HostBackend` with `STATE_SCHEMA_VERSION = 1` and `viui:focus_changed` handoff for companion mods like Menu Mouse.
- **Menu & Stability Fixes:** Eliminated the blank pause frame on Save Game `Esc` exit, routed the `Game` subdrawer natively, redesigned the Money HUD widget, and fixed continuous Photo Studio sliders.

**Companion Addon Packs (`requires = ["viui"]`)**

- [VIUI Pack — Ink & Blade](https://github.com/mraerozz/viui-pack-ink-blade) (`v0.4.0`)
- [VIUI Pack — Survival Cross](https://github.com/mraerozz/viui-pack-survival-cross) (`v0.3.0`)
- Follow the [Luau Cookbook](https://github.com/mraerozz/viui/blob/main/docs/LUAU_COOKBOOK.md) or copy `addons/viui-pack-template` to build your own pack.

# Requirements and installation

1. Use Linux x86_64 with PengVIn.
2. Download the ZIP and checksum from the [v0.4.0 release](https://github.com/mraerozz/viui/releases/tag/v0.4.0). Run `sha256sum -c viui-v0.4.0-linux-x86_64.zip.sha256`.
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

## Version tag

`v0.4.0`

## Offsite release URL

https://github.com/mraerozz/viui/releases/tag/v0.4.0

## Licence

GPL-3.0-or-later

## Tested / supported ports

PengVIn
