# VIUI · Community Mod Portal Submission

Copy the rendered description and installation steps into the rich-text fields.

## 1. Mod title (in English)

VIUI — Customizable PC + Keyboard UI & Luau Framework

## 2. Co-author (optional)

Leave blank.

## 3. Category

Choose UI / HUD / Interface, or Scripts / Tools if no UI category is available.

## 4. Mod description

Copy and paste the plain text below directly (no Markdown syntax).

```text
Customize all UI elements in-game and with Luau — built from the ground up for PC + Keyboard and running 100% standalone on PengVIn (no external menu-mouse mod required). Move and resize every HUD widget live, navigate PC-native menus, wheels, radio, and vehicle panels with mouse and keyboard, or redesign entire screens in hot-reloadable Luau. Switch packs in Pause and use Stock UI to return to the original interface on supported screens.

STOCK VIUI
Drag the minimap by its frame and resize it from a corner. Move, resize, or hide health, armor, focus, and stamina separately. The wheel, Pause menus, Settings, radio, and vehicle controls work without scripts.

HOT-RELOADABLE LUAU
Start with one screen. Draw a meter from live HUD data or arrange the current inventory in a new selector. Save your changes to see them in game. Follow the Luau pack guide for a starter pack:
https://github.com/mraerozz/viui/blob/main/docs/LUAU_PACK_GUIDE.md

SHOWCASE PACKS
• viui-showcase v0.1.10 combines the corner HUD, cross selector, ink menus, and neon radio.
• ink-blade adds brush highlights and a crossed-swords motif to menus while keeping the built-in wheel and radio.
• survival-cross v0.2.12 pairs a segmented HUD with a cross selector. Both cross packs support monochrome and native-color icon modes.

CONTROLS
• Shift+F8 — Open or close the HUD Layout & Theme Editor.
• Shift+F9 — Toggle the Vehicle Control Panel.
• F10 — Toggle the PC Radio Interface.
• Shift+F10 — Toggle the PC Weapon Hotbar.
• Tab — Tap to draw or holster. Hold for the weapon/item wheel. R switches between Weapons and Items, and E activates an item or takes an ammo pack in trunk context (use the mouse wheel to cycle guns in a slot).
• Esc — Open Pause, go back, or close a menu. Switch theme packs using the Pause pack controls or mod.viui.pack <id>.
• Q / E — Change tabs or stations. Arrow keys move focus or adjust values. Enter activates a selection. Delete removes a selected save directly in scripted Save/Load menus (the on-screen delete button uses confirmation).
• X — Open in-vehicle quick select.
Choose Dynamic, Always On, or Off for HUD visibility in the Pause Command Center or PengVIn Mod Options.

GALLERY
Full gallery (15 verified captures — 8 Stock + 7 Showcase):
https://github.com/mraerozz/viui#readme
```

## 5. Requires one of these mods to work? (VISE / ViceHook)

Leave both unchecked. VIUI is a standalone PengVIn mod.

## 6. Installation instructions

Copy and paste the plain text below directly (no Markdown syntax).

```text
1. Use Linux x86_64 with PengVIn installed.
2. Open viui-v0.2.0-linux-x86_64.zip and extract the inner viui/ folder into ~/.local/share/PengVIn/mods/.
3. Confirm viui/mod.toml contains enabled = true and sits beside viui/libviui.so.
4. Launch the game and press Shift+F8 to open the editor.

Source option:
Add https://github.com/mraerozz/viui under Sources in PengVIn Launcher, install VIUI, and enable it under Mods. Source builds require Rust and a C++17 compiler.
```

## 7. Mod images

Drag these files in order. The form accepts JPG, PNG or WebP, up to 15 images at 2 MB each. All 15 files are strictly below 2 MB (1 KB = 1,000 bytes). The cover takes one slot, so the upload omits only `stock_game.jpg` from the README gallery.

1. `docs/store/banner.jpg` — 160.543 KB (cover)
2. `docs/screenshots/stock_f8_editor.jpg` — 284.750 KB
3. `docs/screenshots/stock_weapon_wheel.jpg` — 81.866 KB
4. `docs/screenshots/stock_pause.jpg` — 97.701 KB
5. `docs/screenshots/stock_settings.jpg` — 92.965 KB
6. `docs/screenshots/stock_radio.jpg` — 148.025 KB
7. `docs/screenshots/stock_vehicle_quick_select.jpg` — 150.554 KB
8. `docs/screenshots/stock_vehicle_panel.jpg` — 372.629 KB
9. `docs/screenshots/showcase_hud_armed.jpg` — 279.465 KB
10. `docs/screenshots/showcase_weapon_cross_mono.jpg` — 329.430 KB
11. `docs/screenshots/showcase_weapon_cross_color.jpg` — 261.209 KB
12. `docs/screenshots/showcase_pause_ink.jpg` — 170.029 KB
13. `docs/screenshots/showcase_game_ink.jpg` — 101.549 KB
14. `docs/screenshots/showcase_settings_ink.jpg` — 119.664 KB
15. `docs/screenshots/showcase_radio_neon.jpg` — 166.452 KB

## 8. Use of AI for the images (partially or entirely)

**No.** The screenshots are real 2560×1440 in-game captures resized for publication. Python composited two captures for the banner and drew the emblem and icon from the SVG geometry. No AI-generated visuals were used.

## 9. YouTube video (optional)

Leave blank.

## 10. Version (optional)

0.2.0

## 11. Your mod

Upload `dist/viui-v0.2.0-linux-x86_64.zip` built by `./scripts/package_release.sh`. The form accepts one ZIP, RAR or 7Z archive up to 500 MB.

## 12. GitHub repository

https://github.com/mraerozz/viui

## 13. Use of AI for the creation of this mod

Select **Partially** or **Almost entirely** according to the actual extent of AI assistance in creating the mod.

## 14. Rights/rules declaration checkbox

Check the declaration after confirming the upload contains original GPL-3.0-or-later code and real captures, with no redistributed game files.
