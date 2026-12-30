# VIUI — PC-Native UI Framework & Luau Theme Engine

[![Version](https://img.shields.io/badge/version-0.3.0-d6b06c?style=flat-square)](CHANGELOG.md)
[![License](https://img.shields.io/badge/license-GPL--3.0--or--later-4ba3c7?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Linux%20x86__64%20(PengVIn)-2c2b28?style=flat-square)](#installation)

**VIUI** is a standalone **PC-native UI framework and hot-reloadable Luau theme engine** for PengVIn. It replaces controller-first screens with clean, mouse-and-keyboard-native interfaces out of the box — and lets modders redesign any HUD widget, wheel, radio deck, or full-screen menu in **hot-reloadable Luau** with zero C++ or reverse engineering.

![VIUI Banner — Built-in Coastal Wayfinding Stock UI vs Luau Addon Pack](docs/store/banner.jpg)

---

## Why Build Your UI Mod on VIUI?

- **Zero C++ / Zero RE for creators:** Write pure Luau against live, ABI-verified ViewModels and telemetry (`ctx.hud`, `ctx.wheel`, `ctx.pause`, `ctx.settings`, `ctx.radio`, `ctx.vehicle`, `ctx.saveload`, `ctx.help`, `ctx.photo`, `ctx.alert`).
- **Hot-reload on save:** Edit `ui.luau`, `theme.toml`, `layout.toml`, fonts, or SVG atlases while the game is running — changes appear live without restarting.
- **Standalone addon distribution (`requires = ["viui"]`):** Ship your theme or total UI conversion as a tiny pure-Rust addon mod (`~55 lines`, zero external crates) that registers its `packs/` folder over the PengVIn event bus.
- **Live `Shift+F8` Layout & Theme Studio:** Drag and resize the native 3D minimap and every HUD widget (`HP`, `ARM`, `FOC`, `STM`, Wallet, Weapon, Wanted, Prompts) live in-game, then export directly to a shareable pack folder.
- **100% Standalone Core:** Works out of the box with built-in Coastal Wayfinding (`editorial`) plus `vice-midnight`, `vice-crimson`, `vice-amber`, and `stock` presets — no external menu-mouse mod required.

---

## 5-Minute Luau Quickstart

Show per-meter dynamic vital bars in 20 lines of Luau:

```lua
function on_render_hud(ctx)
    local h = ctx.hud
    if not h or not h.ready or not h.gameplay_active then return false end
    if not (h.show_health or h.show_armor or h.show_focus or h.show_stamina) then return true end

    local d = viui.draw
    local x, y = ctx.screen.width * 0.205, ctx.screen.height * 0.92
    if h.show_health then
        d.rect(x, y, 180, 12, {0.06, 0.06, 0.05, 0.85}, 2)
        d.rect(x + 1, y + 1, 178 * (h.health / math.max(1, h.max_health)), 10, {0.43, 0.73, 0.55, 1.0}, 1)
    end
    return true
end
```

See the full **[5-Minute Luau Modding Cookbook](docs/LUAU_COOKBOOK.md)** and starter mod **[addons/viui-pack-template/](addons/viui-pack-template/README.md)**.

---

## Official Standalone Addon Packs (`requires = ["viui"]`)

Core VIUI (`libviui.so`) stays lean and ships only the built-in presets. Install any of these standalone addon mods under `addons/` to transform entire screens with Luau:

| Addon Mod | Path | What It Adds |
| :--- | :--- | :--- |
| **VIUI Pack — Ink & Blade** | [`mraerozz/viui-pack-ink-blade`](https://github.com/mraerozz/viui-pack-ink-blade) | Dark ink-wash & torn-paper Pause, Settings, Help, Save/Load, Alert, and Photo Studio menus. |
| **VIUI Pack — Survival Cross** | [`mraerozz/viui-pack-survival-cross`](https://github.com/mraerozz/viui-pack-survival-cross) | Minimalist cross weapon/item selector with monochrome or color icons + segmented corner HUD. |
| **VIUI Pack — Starter Template** | `addons/viui-pack-template` | Minimal 55-line Rust registrar + starter Luau HUD pack for building and sharing your own addon mod. |

---

## Built-in Coastal Wayfinding Stock UI

| Pause Command Center | PC-First Settings |
| :---: | :---: |
| ![Pause](images/stock_pause.jpg) | ![Settings](images/stock_settings.jpg) |
| **Weapon & Item Wheel** | **Live `Shift+F8` HUD Studio** |
| ![Wheel](images/stock_weapon_wheel.jpg) | ![Editor](images/stock_f8_editor.jpg) |
| **Dynamic HUD (Per-Meter)** | **PC Radio Deck** |
| ![HUD](images/stock_hud_gameplay.jpg) | ![Radio](images/stock_radio.jpg) |
| **Vehicle Control Panel** | **Ink & Blade Addon Pack** |
| ![Vehicle](images/stock_vehicle_panel.jpg) | ![Ink & Blade](images/04_showcase_pause_ink.jpg) |

---

## Controls

| Key | Action |
| :--- | :--- |
| **`Shift+F8`** | Open / close the live HUD Layout & Theme Editor |
| **`Shift+F9`** | Toggle the Vehicle Control Panel |
| **`F10`** | Toggle the PC Radio Interface |
| **`Shift+F10`** | Toggle the PC Weapon Hotbar |
| **`Tab`** | Tap to draw/holster; hold for the Weapon/Item Wheel (`R` switches tabs, mouse hover/click selects and activates, scroll cycles) |
| **`Esc`** | Open Pause, navigate back, or close active menu |
| **`Q / E`** | Switch tabs / radio stations |
| **`X`** | Open in-vehicle Quick Select |

HUD visibility modes (**Dynamic**, **Always On**, **Off**) can be switched from the Pause Command Center or PengVIn Mod Options. In **Dynamic** mode, `HP`, `ARM`, `FOC`, and `STM` animate independently right beside the minimap (no empty 0% armor bars, no idle focus bars, and zero overlap with the vehicle name banner).

---

## Native Rust SDK (`viui-sdk`)

Native PengVIn mods can integrate directly with VIUI over the PengVIn event bus (`viui:ready`, `viui:register_plugin`, `viui:register_pack_dir`, `viui:register_panel`, `viui:panel_action`, `viui:theme_changed`). See [`crates/viui-sdk/src/lib.rs`](crates/viui-sdk/src/lib.rs).

---

## Installation

1. **Linux x86_64** with PengVIn installed.
2. Download the release archive and `.sha256` checksum from [Releases](https://github.com/mraerozz/viui/releases).
3. Extract `viui/` into `~/.local/share/PengVIn/mods/` and ensure `enabled = true` in `viui/mod.toml` beside `libviui.so`.
4. *(Optional)* Extract any `viui-pack-*/` addon folder into `~/.local/share/PengVIn/mods/` with `enabled = true`.

### Building from Source

```bash
# Core framework (builds strictly libviui.so)
cargo build --profile release --locked

# Any standalone addon pack mod (pure Rust, zero crates.io downloads)
cargo build --profile release --locked --manifest-path addons/viui-pack-ink-blade/Cargo.toml
cargo build --profile release --locked --manifest-path addons/viui-pack-survival-cross/Cargo.toml
```

---

## License

Code is licensed under **GPL-3.0-or-later** ([LICENSE](LICENSE)). Bundled Noto fonts are licensed under **SIL OFL-1.1** ([THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)).
