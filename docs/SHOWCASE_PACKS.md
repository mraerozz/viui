# Showcase packs

## Start with Stock VIUI

Press **Shift+F8** in `vice-midnight` to position the four vitals bars independently. The editor uses the live minimap rectangle for its move and resize handles (live-verified at 16:9 `2560×1440`; unit-tested at 16:9 and 21:9, with live 21:9 checks pending). The [Stock gallery](../README.md#step-1--built-in-stock-viui-zero-scripting-needed) shows the editor, wheel, Pause, Game, Settings and radio at 1920×1080.

## Build a Luau screen

Use the [Luau Pack Guide](LUAU_PACK_GUIDE.md) to create a pack under `~/.local/share/PengVIn/mods/.pengvin/data/viui/packs/`. Save edits to reload the pack in game. Read `ctx.keys` for navigation and return `false` from a render hook to use the built-in screen.

## Choose an included pack

Select a pack from the Pause Command Center pack rows or **Next Theme Pack** button, or use **Active Theme Pack** in options. With the developer console enabled, use `mod.viui.pack <id>`.

| Pack | What changes |
|---|---|
| `viui-showcase` v0.1.10 | Combines Ink & Blade menus, the Survival Cross selector and corner HUD, and the neon radio deck. |
| `ink-blade` | Replaces transitions, Pause, Game, Settings, PengVIn options, Help, Save/Load, alerts and Photo. Keeps the built-in wheel and radio. |
| `survival-cross` v0.2.12 | Uses `on_render_wheel` and `on_render_hud` for a shoulder-level weapon, item and trunk cross and a segmented corner HUD. Keeps the built-in menus and radio. |

The combined pack adds an FM dial, animated equalizer, station logos, track scrubber, volume and six presets through `on_render_radio`. The [gallery](../README.md) has 15 verified captures (8 Stock + 7 Showcase). The fourth Launcher preview shows the [Ink & Blade Pause Command Hub](screenshots/showcase_pause_ink.jpg).

### Controls

`Shift+F8` toggles the HUD Layout & Theme Editor. Use `Shift+F9` for the Vehicle Control Panel, `F10` for the PC Radio Interface and `Shift+F10` for the PC Weapon Hotbar. Set HUD visibility (`Dynamic`, `Always On` or `Off`) in the Pause Command Center or PengVIn Mod Options.

Tap `Tab` to draw or holster. Hold it for the wheel, where `R` switches Weapons/Items and `E` activates an item or takes an ammo pack in trunk context. Use `Esc` to open Pause, go back or close. Switch theme packs from Pause pack controls or `mod.viui.pack <id>`. Use `Q` / `E` for tabs or stations, arrow keys to navigate or adjust, `Enter` to confirm and `Delete` to remove a selected save (direct in scripted menus; button uses confirmation). Press `X` for in-vehicle quick select.

### Compare wheel artwork

Both cross packs read `ctx.wheel.color_icons` live. Set **Weapon Wheel: Color Native Icons** (`wheel_color_icons`) in VIUI settings or run `mod.viui.weapon icons <mono|color|toggle>` with one of these arguments.

| Argument | Result |
|---|---|
| `mono` | [White silhouettes](screenshots/showcase_weapon_cross_mono.jpg) on smoky glass, the default |
| `color` | [Full-color native artwork](screenshots/showcase_weapon_cross_color.jpg) in the same slots |
| `toggle` | Switch modes without reloading the pack |
