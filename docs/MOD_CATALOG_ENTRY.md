# VIUI · PengVIn Mod Browser

## Catalog entry

In `catalog.json` on the catalog's `mods` branch, update the object below inside the top-level `linked` array. Keep existing entries and the catalog's schema version.

```json
{
  "id": "viui",
  "name": "VIUI",
  "version": "0.4.0",
  "author": "mraerozz",
  "category": "UI",
  "summary": "Customize all UI elements in-game and with Luau. Built from the ground up for PC + Keyboard.",
  "description": "100% standalone PC + Keyboard UI framework for PengVIn. Customize every HUD element live in-game, use native mouse/keyboard menus, wheels, radio, and vehicle controls, or redesign any screen with hot-reloadable Luau packs.",
  "library": "libviui.so",
  "source": "https://github.com/mraerozz/viui/tree/7f9209a8b6737f3c702eb65a1d80d04ff756179c",
  "cxx": true,
  "icon": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"48\" height=\"48\" viewBox=\"0 0 48 48\">\n  <defs>\n    <linearGradient id=\"slate\" x2=\"1\" y2=\"1\">\n      <stop stop-color=\"#1e3347\"/>\n      <stop offset=\".52\" stop-color=\"#0e162e\"/>\n      <stop offset=\"1\" stop-color=\"#332672\"/>\n    </linearGradient>\n  </defs>\n  <rect width=\"48\" height=\"48\" rx=\"9\" fill=\"url(#slate)\"/>\n  <path d=\"M7 16V7h9m16 0h9v9m0 16v9h-9m-16 0H7v-9\" fill=\"none\" stroke=\"#44efff\" stroke-width=\"2\"/>\n  <path fill=\"#44efff\" d=\"M10 20h8v8h-8zm20 0h8v8h-8z\"/>\n  <path fill=\"#fff\" d=\"M20 10h8v8h-8zm0 20h8v8h-8zm0-10h8v8h-8z\"/>\n</svg>\n"
}
```

### Source and artwork rules

- A linked entry needs a unique `id`, a display `name`, a `library` filename and a pinned `source`. Keep it out of `mods`. Older launchers ignore `linked` and can reject a catalog with a source link in `mods`.
- Use a Sources-compatible folder link. VIUI has both `mod.toml` and `Cargo.toml` at the repository root. For a nested package the folder follows the commit. Branches, tags and short hashes are invalid. Omit both `path` and `workspace`.
- The Launcher fetches the pin and builds the `release` profile. Luau needs a C++ compiler, so keep `cxx` enabled. Pin a newer commit to offer an update.
- The inline `icon` is the JSON-escaped text of [icon.svg](../icon.svg), limited to 64 KiB. Refresh it whenever the tile changes. The installed package supplies its own icon, README and up to six PNG/JPEG previews in filename order under `images/`.
- Keep README images inside the package, using PNG/JPEG only, at most 16 files of up to 8 MiB each. The Launcher reads up to 128 KiB and 500 README blocks. It opens HTTP and HTTPS links only.

## GitHub Release body (v0.4.0)

```markdown
## What's Changed in v0.4.0

- **Portable Core & `viui-sdk` Interop:** Extracted `viui-core` behind `HostBackend` with zero direct host-crate dependency, hardened event-bus payload validation/caps (32 KiB), and added `STATE_SCHEMA_VERSION = 1` + `viui:focus_changed` handoff for companion cursor mods.
- **In-Vehicle X-Menu (`HUD_QUICK_SELECT`) ViewModel-First Fixes:** Resolved the owning `FocusController` on the carousel viewport (`0x36f95c45`), switched to top-level `FocusController::Navigate` (`0x14232ffc0` / `0x142a29b60`) with logical publication-index tracking (`0x142a801e0`) across wrapped cells, prevented duplicate tab/center publication, and added `mod.viui.vehicle_menu diag`.
- **Radio Library & Custom Playlists:** Added `radio_library.toml`, `PlaylistController`, F10 favorites and playlists tabs, in-car Radio tab toggle, `favorite_radio_song`, and `IS_RADIO_RETUNING` guarding with auto power-on.
- **Direct Keyboard Keypad Input:** Added direct keyboard input (`0`–`9`, numpad, `Backspace`, `C` clear, native `Enter`/`Esc`) with a borderless controls legend centered beside the 3D keypad.
- **UI & Stability Fixes:** Fixed `STREAM_RELEASE` ABI return handling (no blank pause screen on Save Game `Esc` exit), routed the `Game` subdrawer natively, redesigned the Money HUD widget, drove continuous Photo Studio sliders via `SET_CONTROL_VALUE_NEXT_FRAME`, fixed PengVIn options scrolling, and added RAII cleanup for unit-test temp directories.

### Companion Releases
- [VIUI Pack — Ink & Blade v0.4.0](https://github.com/mraerozz/viui-pack-ink-blade/releases/tag/v0.4.0)
- [Menu Mouse v0.6.16](https://github.com/mraerozz/pengvin-menu-mouse/releases/tag/v0.6.16)

### Install
1. Verify checksum: `sha256sum -c viui-v0.4.0-linux-x86_64.zip.sha256`
2. Extract `viui/` into `~/.local/share/PengVIn/mods/` and confirm `enabled = true` in `mod.toml`.
```
