# VIUI · PengVIn Mod Browser

## Catalog entry

In `catalog.json` on the catalog's `mods` branch, append the object below to the top-level `linked` array. Create that array if absent. Keep existing entries and the catalog's schema version. Replace `<COMMIT_SHA>` with the full 40-hex commit containing the release files before publishing.

```json
{
  "id": "viui",
  "name": "VIUI",
  "version": "0.2.0",
  "author": "mraerozz",
  "category": "UI",
  "summary": "Customize all UI elements in-game and with Luau. Built from the ground up for PC + Keyboard.",
  "description": "100% standalone PC + Keyboard UI framework for PengVIn. Customize every HUD element live in-game, use native mouse/keyboard menus, wheels, radio, and vehicle controls, or redesign any screen with hot-reloadable Luau packs.",
  "library": "libviui.so",
  "source": "https://github.com/mraerozz/viui/tree/<COMMIT_SHA>",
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

## GitHub Release body

Copy the Markdown below for the Linux x86_64 release. Attach the ZIP and its matching checksum.

```markdown
## VIUI v0.2.0 · Customize all UI elements in-game and with Luau

**Built from the ground up for PC + Keyboard** — 100% standalone on PengVIn.

Place health, armor, focus and stamina independently. The minimap selection frame follows the live map bounds (live-verified at 16:9 `2560×1440`; unit-tested at 16:9 and 21:9, with live 21:9 checks pending). The built-in wheel, Pause, Settings and radio work without scripts.

**Build your own screen** with hot-reloadable Luau. Read live input from `ctx.keys` and switch wheel artwork with `ctx.wheel.color_icons`.

**Try the included packs** from the Pause pack controls or with `mod.viui.pack <id>`.

- `viui-showcase` v0.1.10 combines the corner HUD, cross selector, ink menus and neon radio.
- `ink-blade` changes the menus while keeping the built-in wheel and radio.
- `survival-cross` v0.2.12 pairs the corner HUD with a cross selector. Choose white silhouettes or full-color native artwork in either cross pack.

`Shift+F8` toggles the HUD Layout & Theme Editor. Use `Shift+F9` for the Vehicle Control Panel, `F10` for the PC Radio Interface and `Shift+F10` for the PC Weapon Hotbar. Set HUD visibility (`Dynamic`, `Always On` or `Off`) in the Pause Command Center or PengVIn Mod Options.

Tap `Tab` to draw or holster. Hold it for the wheel, where `R` switches Weapons/Items and `E` activates an item or takes an ammo pack in trunk context. Use `Esc` to open Pause, go back or close. Switch theme packs from Pause pack controls or `mod.viui.pack <id>`. Use `Q` / `E` for tabs or stations, arrow keys to navigate or adjust, `Enter` to confirm and `Delete` to remove a selected save (direct in scripted menus; button uses confirmation). Press `X` for in-vehicle quick select.

The gallery has 15 verified captures (8 Stock + 7 Showcase).

[Browse the gallery](https://github.com/mraerozz/viui/tree/v0.2.0#readme) · [Write a Luau pack](https://github.com/mraerozz/viui/blob/v0.2.0/docs/LUAU_PACK_GUIDE.md)

### Install

Download both assets into the same folder and run `sha256sum -c viui-v0.2.0-linux-x86_64.zip.sha256`. After the check passes, extract the inner `viui/` folder from `viui-v0.2.0-linux-x86_64.zip` into `~/.local/share/PengVIn/mods/`. The package is enabled by default and includes six Launcher previews.
```
