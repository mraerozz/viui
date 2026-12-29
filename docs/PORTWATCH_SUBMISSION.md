# VIUI · PortWatch Submission

## Mod name

VIUI

## Category

Choose UI / HUD if listed, otherwise Script hooks.

## Public Git repository URL

https://github.com/mraerozz/viui

## Ownership verification token

`portwatch-verify-9h94ih9bdkgw`

Stored in `.portwatch` at the repository root.

## Short summary

Customize all UI elements in-game and with Luau. Built from the ground up for PC + Keyboard.

## Full description

Copy the contents of the following block.

```markdown
# VIUI

Customize all UI elements in-game and with Luau — **built from the ground up for PC + Keyboard** and running **100% standalone on PengVIn** (no external menu-mouse mod required). Move and resize every HUD widget live, navigate PC-native menus, wheels, radio, and vehicle panels with mouse and keyboard, or redesign entire screens in hot-reloadable Luau. Switch packs in Pause and use *Stock UI* to return to the original interface on supported screens.

**Stock VIUI**

Drag the minimap by its frame and resize it from a corner. Move, resize or hide health, armor, focus and stamina separately. The wheel, Pause menus, Settings and radio work without scripts.

**Hot-Reloadable Luau**

Start with one screen. Draw a meter from live HUD data or arrange the current inventory in a new selector. Save your changes to see them in game. Follow the [Luau pack guide](https://github.com/mraerozz/viui/blob/main/docs/LUAU_PACK_GUIDE.md) for a starter pack.

**Showcase Packs**

- **viui-showcase v0.1.10** combines the corner HUD, cross selector, ink menus and neon radio.
- **ink-blade** adds brush highlights and a crossed-swords motif to menus while keeping the built-in wheel and radio.
- **survival-cross v0.2.12** pairs a segmented HUD with a cross selector. Both cross packs support monochrome and native-color icon modes.

**Controls**

- **Shift+F8** opens or closes the HUD Layout & Theme Editor.
- **Shift+F9** toggles the Vehicle Control Panel.
- **F10** toggles the PC Radio Interface.
- **Shift+F10** toggles the PC Weapon Hotbar.
- Tap **Tab** to draw or holster. Hold it for the weapon/item wheel. **R** switches between Weapons and Items, and **E** activates an item or takes an ammo pack in trunk context (use the mouse wheel to cycle guns in a slot).
- **Esc** opens Pause, goes back or closes a menu. Switch theme packs using the Pause pack controls or `mod.viui.pack <id>`.
- **Q/E** changes tabs or stations. **Arrow keys** move focus or adjust values. **Enter** activates a selection. **Delete** removes a selected save directly in scripted Save/Load menus (the on-screen delete button uses confirmation).
- **X** opens in-vehicle quick select.

Choose **Dynamic**, **Always On** or **Off** for HUD visibility in the Pause Command Center or PengVIn Mod Options.

**Gallery**

The [gallery](https://github.com/mraerozz/viui#readme) has 15 verified captures (8 Stock + 7 Showcase).

# Requirements and installation

1. Use Linux x86_64 with PengVIn.
2. Download the ZIP and checksum from the [v0.2.0 release](https://github.com/mraerozz/viui/releases/tag/v0.2.0). Run `sha256sum -c viui-v0.2.0-linux-x86_64.zip.sha256` in the download folder.
3. After verification, extract the inner `viui/` folder into `~/.local/share/PengVIn/mods/`.
4. Check that `viui/mod.toml` contains `enabled = true` and sits beside `viui/libviui.so`. Launch the game and press `Shift+F8`.
```

## Offsite banner / cover URL

https://raw.githubusercontent.com/mraerozz/viui/main/docs/store/banner.jpg

## Offsite icon URL

https://raw.githubusercontent.com/mraerozz/viui/main/docs/store/icon_256.png

## More gallery image URLs

```
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_f8_editor.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_vehicle_quick_select.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/stock_vehicle_panel.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/showcase_hud_armed.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/showcase_weapon_cross_mono.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/showcase_pause_ink.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/showcase_settings_ink.jpg
https://raw.githubusercontent.com/mraerozz/viui/main/docs/screenshots/showcase_radio_neon.jpg
```

## Initial version tag

`v0.2.0`

## Offsite release URL

https://github.com/mraerozz/viui/releases/tag/v0.2.0

## Licence

GPL-3.0-or-later

## Tested / supported ports

PengVIn

## Pre-submit publishing checklist

- [ ] Push `main` to GitHub with the root token and all artwork.
- [ ] Run `./scripts/preflight.sh` and `./scripts/package_release.sh`. Verify the checksum in `dist/`.
- [ ] Tag and publish `v0.2.0` with `viui-v0.2.0-linux-x86_64.zip` and its `.sha256` file.
- [ ] Verify all ten `raw.githubusercontent.com` URLs above return HTTP 200.
