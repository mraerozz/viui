# Getting Started with VIUI

## Installation

1. Copy the `viui` folder from the release archive into your PengVIn mods directory (`~/.local/share/PengVIn/mods/viui/`).
2. Ensure `mod.toml` inside the installed folder has `enabled = true`.
3. Launch the game normally. VIUI runs **100% standalone** with zero dependency on any external menu-mouse mod.

## Default Controls & Hotkeys

| Key | Action |
|---|---|
| `Shift+F8` | Open or close the HUD Layout & Theme Editor |
| `Shift+F9` | Toggle the Vehicle Control Panel |
| `F10` | Toggle the PC Radio Interface |
| `Shift+F10` | Toggle the PC Weapon Hotbar |
| `Tab` | Tap to draw or holster. Hold for the weapon/item wheel. |
| `R` | Switch between Weapons and Items in the wheel or cycle theme packs in Pause |
| `E` | Swap weapons in the wheel |
| `Esc` | Open Pause, go back or close |
| `Q` / `E` | Switch tabs or step through stations |
| `Arrow keys` | Move focus, scroll or adjust a value |
| `Enter` | Activate the selection or tune a station |
| `Delete` | Delete the selected save directly in scripted Save/Load menus (the on-screen delete button uses confirmation) |
| `X` | Open in-vehicle quick select |

Choose the HUD visibility mode (`Dynamic`, `Always On` or `Off`) in the Pause Command Center or PengVIn Mod Options.

## Independent HUD Widgets (`Shift+F8` Layout Editor)

Press **`Shift+F8`** in gameplay to drag, resize, toggle visibility, or toggle per-widget backgrounds for every HUD element independently:

| Widget ID | Label |
|---|---|
| `hud_health` | Health Bar |
| `hud_armor` | Armor Bar |
| `hud_focus` | Focus Meter |
| `hud_stamina` | Stamina Bar |
| `hud_wanted` | Wanted Stars |
| `hud_money` | Cash / Bank |
| `hud_weapon` | Weapon & Ammo |
| `hud_prompts` | Prompts Bar |
| `minimap` | Minimap & Frame |
| `radio_panel` | Radio Panel |

Legacy `layout.toml` files containing `hud_vitals` are automatically split into `hud_health`, `hud_armor`, `hud_focus`, and `hud_stamina` on load while preserving visibility and background flags.

## Switching Packs & Stock UI Fallback

- Press **`R`** inside Pause or select **Active Theme Pack** in Command Hub to cycle packs (`viui-showcase`, `ink-blade`, `survival-cross`, or your own pack).
- Every replaced screen provides a **`Stock UI`** toggle pill to return cleanly to the built-in Rust or vanilla screen at any time.

## Console Commands (`dev.console_socket = true`)

| Command | Description |
|---|---|
| `mod.viui.status` | Print JSON status, hooks, transitions, prewarm & minimap telemetry |
| `mod.viui.pack <id>` | Switch active theme pack |
| `mod.viui.pause on\|off\|replace\|dock` | Control custom Pause replacement mode |
| `mod.viui.pause nav <settings\|pengvin\|help\|load\|map>` | Navigate from Pause |
| `mod.viui.ui_back` | Trigger the guarded UI Back path on the active custom submenu |
| `mod.viui.radio open\|close\|toggle` | Control the custom Radio panel |
| `mod.viui.layout ...` | Adjust individual HUD widget positions/scales/visibility |
