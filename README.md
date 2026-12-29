# <img src="docs/icon.png" width="48" height="48" alt=""> VIUI

**Customize all UI elements in-game and with Luau. Built from the ground up for PC + Keyboard.**

VIUI is a 100% standalone PC + Keyboard UI framework for PengVIn (no external menu-mouse mod required). Move and resize every HUD element live in-game, navigate PC-native menus, wheels, radio and vehicle controls with mouse and keyboard, or redesign entire screens in hot-reloadable Luau. Switch packs from Pause without restarting.

[Installation](#installation) · [Controls](#controls) · [Documentation](#documentation)

## Step 1 — Built-In Stock VIUI (Zero Scripting Needed)

These screens use the built-in Rust interface with the `vice-midnight` theme. You can use every feature in this section without writing a script.

### Shift+F8 layout editor

Drag the minimap by its frame and resize it from the corner. The selection box follows the live map bounds (live-verified at 16:9 `2560×1440`; unit-tested at 16:9 and 21:9, with live 21:9 and in-vehicle radar checks pending). Move, resize or hide health, armor, focus and stamina independently.

![Shift+F8 editor with the selection frame aligned to the minimap and four separate vitals bars](docs/screenshots/stock_f8_editor.jpg)

### Weapon wheel

Hold **Tab** to open the eight-slot radial selector. Press **R** to switch between weapons and items.

![Eight weapon slots around the center readout](docs/screenshots/stock_weapon_wheel.jpg)

### Pause & local Game menu

Open the Command Center with **Esc**. Select **Game** to reach Save, Load and New Game directly within Pause.

![Pause Command Center with navigation cards](docs/screenshots/stock_pause.jpg)

![Local Game menu with save, load and new game actions](docs/screenshots/stock_game.jpg)

### Settings

Switch categories with **Q** and **E**, then use the arrow keys to select a row and adjust its value.

![Stock Settings tabs and adjustable rows](docs/screenshots/stock_settings.jpg)

### Radio tuner

Press **F10** to browse 22 stations by their circular logos, tune a station or adjust the volume.

![Radio tuner with circular station logos and playback controls](docs/screenshots/stock_radio.jpg)

### In-vehicle interactions

Press **X** in a vehicle to open quick select. Switch between Vehicle, Radio and On Demand, or browse stations and choose **Turn On**.

![In-vehicle quick select with Cocoteo FM selected and the vehicle card at lower right](docs/screenshots/stock_vehicle_quick_select.jpg)

Press **Shift+F9** to open the interactive Vehicle Control Panel. Toggle the engine, lights and hazards, or open individual doors, the hood and the trunk.

![Vehicle Control Panel with individual door controls and HUD bars above the minimap](docs/screenshots/stock_vehicle_panel.jpg)

## Step 2 — Customize Everything in Hot-Reloadable Luau

Start with one screen. Add `on_render_hud(ctx)` to draw your own meters or `on_render_wheel(ctx)` to arrange the same inventory in a different shape. Return `true` when you draw the screen or `false` to use the built-in view.

- Use `on_render_pause`, `on_render_settings` and `on_render_radio` to build menus and a tuner around live data. Read key presses from `ctx.keys` and trigger actions through `viui.actions`.
- Switch **Weapon Wheel: Color Native Icons** (`wheel_color_icons`) live. A wheel hook reads the choice from `ctx.wheel.color_icons`.
- Save changes to `ui.luau`, `theme.toml` or `layout.toml` to see them in game.

The [Luau Pack Guide](docs/LUAU_PACK_GUIDE.md) includes a starter pack, hook signatures and drawing examples.

## Step 3 — Built-In Showcase UI (`viui-showcase`)

Switch packs from the Pause Command Center pack selector or **Next Theme Pack** button (or run `mod.viui.pack <id>` in the console). Choose **`viui-showcase`** for all the screens below, **`ink-blade`** for menus alone or **`survival-cross`** for the selector and HUD. Use **Stock UI** to return to the original interface on supported screens.

### Corner HUD & framed minimap

A segmented C-shaped meter keeps vitals in the corner beside the durability marks. A thin frame separates the minimap from the scene.

![Armed HUD with a segmented arc, durability dashes and framed minimap](docs/screenshots/showcase_hud_armed.jpg)

### Weapon & item cross — monochrome and native color

**Monochrome** uses white silhouettes on smoky glass. The dots and down arrow show the first of three equipment choices. Total ammo and the double-ring **E** swap prompt sit beside the selection.

![White Survival Cross with equipment position, 97 total ammo and swap prompt](docs/screenshots/showcase_weapon_cross_mono.jpg)

**Native color** keeps the same layout and draws the original artwork. Run `mod.viui.weapon icons toggle` in the developer console to compare the two modes.

![Survival Cross with full-color native weapon icons](docs/screenshots/showcase_weapon_cross_color.jpg)

### Pause & local Game hub

In the Ink & Blade Pause Command Hub, a paper-brush stroke highlights **COMMAND** beside crossed swords. A red diamond marks **SESSION DOSSIER**, where you can check live health, wallet and bank balances.

![Ink & Blade COMMAND hub with Mission, Game & Modules, UI Overrides & Pack and live session telemetry](docs/screenshots/showcase_pause_ink.jpg)

The Ink & Blade Game tab keeps the same navigation strip in view while you choose a save or start a new game.

![Ink and Blade Game tab with top navigation, brush stroke and crossed swords](docs/screenshots/showcase_game_ink.jpg)

### Settings & control map

Scan actions and their keycaps side by side in the two-column control map.

![Ink and Blade Settings with two columns of controls and keycaps](docs/screenshots/showcase_settings_ink.jpg)

### Neon radio deck

Tune by station logo or recall a preset. The FM dial and equalizer sit above the playback controls.

![Neon radio deck with FM scale, equalizer, stations and presets](docs/screenshots/showcase_radio_neon.jpg)

## Controls

| Key | Action |
|---|---|
| `Shift+F8` | Open or close the HUD Layout & Theme Editor |
| `Shift+F9` | Toggle the Vehicle Control Panel |
| `F10` | Toggle the PC Radio Interface |
| `Shift+F10` | Toggle the PC Weapon Hotbar |
| `Tab` | Tap to draw or holster. Hold for the weapon/item wheel. |
| `R` | Switch between Weapons and Items in the wheel |
| `E` | Activate an item or take an ammo pack in trunk context (use mouse wheel to cycle guns in a slot) |
| `Esc` | Open Pause, go back or close |
| `Q` / `E` | Switch tabs or step through stations |
| `Arrow keys` | Move focus, scroll or adjust a value |
| `Enter` | Activate the selection or tune a station |
| `Delete` | Delete the selected save directly in scripted Save/Load menus (the on-screen delete button uses confirmation) |
| `X` | Open in-vehicle quick select |

Choose the HUD visibility mode (`Dynamic`, `Always On` or `Off`) in the Pause Command Center or PengVIn Mod Options.

## Installation

**PengVIn Launcher** — If your Mod Browser catalog lists VIUI, select **Install** and enable VIUI under **Mods**. Source installs need Rust and a C++ compiler. You can also add this repository through **Sources**.

**Manual ZIP** — Download the Linux x86_64 archive and its checksum from [Releases](https://github.com/mraerozz/viui/releases). Verify the ZIP with `sha256sum -c viui-v0.2.0-linux-x86_64.zip.sha256`, then extract the inner `viui/` folder into `~/.local/share/PengVIn/mods/`. Check that `viui/mod.toml` and `viui/libviui.so` sit together. The release copy is enabled by default.

## Building from source

Use the Rust toolchain pinned in `rust-toolchain.toml`, a C++17 compiler for Luau, Python 3 and `zip`. Cache dependencies with `cargo fetch --locked` before the offline build.

```bash
./scripts/preflight.sh
./scripts/package_release.sh
```

The ZIP and SHA-256 checksum appear in `dist/`. The repository keeps `enabled = false` in `mod.toml`.

## Documentation

- [Getting started](docs/GETTING_STARTED.md) — widget IDs, shortcuts and console commands
- [Luau pack guide](docs/LUAU_PACK_GUIDE.md) — hook reference and starter code
- [Showcase packs](docs/SHOWCASE_PACKS.md) — pack versions, controls and gallery
- [Changelog](CHANGELOG.md) — release highlights

## Contact

Discord: mraerozz
