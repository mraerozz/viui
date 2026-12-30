# Standalone Addon Packs (`requires = ["viui"]`)

Core **VIUI** ships only the built-in **Coastal Wayfinding** (`editorial`) Stock UI plus `vice-midnight`, `vice-crimson`, `vice-amber`, and `stock` presets. Full Luau theme conversions ship as tiny standalone pure-Rust PengVIn addon mods that register their `packs/` directory over the event bus (`viui:register_pack_dir`).

## Official Addon Mods

| Addon Mod | Pack ID | Repository | What Changes |
| :--- | :--- | :--- | :--- |
| **VIUI Pack — Ink & Blade** | `ink-blade` | [mraerozz/viui-pack-ink-blade](https://github.com/mraerozz/viui-pack-ink-blade) | Dark ink-wash & torn-paper Pause, Game, Settings, PengVIn options, Help, Save/Load, Alert, and Photo Studio menus. Keeps the built-in wheel and radio. |
| **VIUI Pack — Survival Cross** | `survival-cross` | [mraerozz/viui-pack-survival-cross](https://github.com/mraerozz/viui-pack-survival-cross) | Minimalist shoulder-anchored weapon/item/trunk cross selector and segmented corner HUD. Keeps the built-in menus and radio. |
| **VIUI Pack — Starter Template** | `template` | `addons/viui-pack-template/` | Minimal 55-line Rust registrar + starter Luau pack for building and sharing your own addon mod. |

## Install & Switch Packs

1. Install and enable **VIUI** first (`~/.local/share/PengVIn/mods/viui/`).
2. Extract the addon folder (`viui-pack-ink-blade/` or `viui-pack-survival-cross/`) into `~/.local/share/PengVIn/mods/` with `enabled = true` in its `mod.toml`.
3. Select the pack from the Pause Command Center pack rows, **Next Theme Pack**, PengVIn Mod Options, or `mod.viui.pack <id>` with the developer console enabled.

## Controls

- `Shift+F8` toggles the HUD Layout & Theme Editor.
- `Shift+F9` toggles the Vehicle Control Panel.
- `F10` toggles the PC Radio Interface; `Shift+F10` toggles the PC Weapon Hotbar.
- `Tab` taps to draw/holster or holds for the wheel (`R` switches Weapons/Items, mouse hover/click selects and activates, scroll cycles).
- `Esc` opens Pause, navigates back, or closes the active menu.
- `Q` / `E` switches tabs or radio stations; arrow keys navigate/adjust; `Enter` confirms.
- `Delete` triggers Save/Load deletion with host confirmation required on every delete.
- `X` opens in-vehicle quick select.

## Compare Wheel Artwork (Survival Cross)

`survival-cross` reads `ctx.wheel.color_icons` live. Set **Weapon Wheel: Color Native Icons** (`wheel_color_icons`) in VIUI settings or run `mod.viui.weapon icons <mono|color|toggle>`:

| Argument | Result |
| :--- | :--- |
| `mono` | [White silhouettes](screenshots/showcase_weapon_cross_mono.jpg) on smoky glass (default) |
| `color` | [Full-color native artwork](screenshots/showcase_weapon_cross_color.jpg) in the same slots |
| `toggle` | Switch modes without reloading the pack |

## Build Your Own Addon

See the [5-Minute Luau Modding Cookbook](LUAU_COOKBOOK.md) and [Luau Pack Guide](LUAU_PACK_GUIDE.md).
