# Changelog

## v0.4.0

- **Portable Core & `viui-sdk` Interop:**
  - Extracted `viui-core` behind the `HostBackend` trait with zero direct host-crate dependency, enabling portable addons and multi-port backend work.
  - Hardened the `viui-sdk` event bus (`STATE_SCHEMA_VERSION = 1`, `viui:state_query`/`state_reply`/`state_changed`/`unregister_panel`, `viui:focus_changed` handoff for companion cursor mods, and 32 KiB payload caps).
- **In-Vehicle X-Menu (`HUD_QUICK_SELECT`) ViewModel-First Fixes:**
  - Resolved the owning `FocusController` on the carousel viewport (`0x36f95c45`) via validated ancestor traversal instead of assuming the list owns the controller.
  - Switched carousel stepping to top-level `FocusController::Navigate` (`0x14232ffc0` / `0x142a29b60`) with logical publication-index tracking (`0x142a801e0`) across wrapped/recycled children, fixing outer-icon jumping and wrong-station selection.
  - Removed the hard tab focus rejection gate, prevented duplicate publication on tab and center clicks, restored explicit Luau station selection, and added `mod.viui.vehicle_menu diag` with a bounded 16-event trace buffer.
- **Radio Library & Custom Playlists:**
  - Added `radio_library.toml`, `PlaylistController`, F10 favorites and playlists tabs, in-car Radio tab toggle, `favorite_radio_song`, and `IS_RADIO_RETUNING` guarding with auto power-on.
- **Direct Keyboard Keypad Input:**
  - Added direct keyboard input (`0`–`9`, numpad, `Backspace`, `C` clear, native `Enter`/`Esc`) with a borderless controls legend that remains visible through `overlay_idle` and centers beside the 3D keypad.
- **UI, Menu & Stability Fixes:**
  - Fixed `STREAM_RELEASE` ABI return handling (`-> u8`), eliminating the blank pause screen when exiting Save Game with `Esc`.
  - Routed the `Game` subdrawer natively, redesigned the Money HUD widget, drove continuous Photo Studio sliders via `SET_CONTROL_VALUE_NEXT_FRAME`, and fixed PengVIn options scrolling.
  - Migrated unit-test temp directories to RAII (`Drop`) cleanup guards (`0` leftover `/tmp/viui*` dirs).

## v0.3.0

- **Framework-First Architecture + Standalone Addon Packs (`requires = ["viui"]`):**
  - Core `libviui.so` now ships only the 5 built-in presets (`editorial`, `vice-midnight`, `vice-crimson`, `vice-amber`, `stock`) and core assets (`crates/viui/assets/`).
  - Extracted `viui-pack-ink-blade` and `viui-pack-survival-cross` into standalone pure-Rust PengVIn addon mods under `addons/` (zero external crates.io dependencies) plus `addons/viui-pack-template` for modders.
  - `PackManager` now persists `desired_pack_id` across late addon registration and prioritizes plugin-registered pack directories over stale pre-v0.3 copies.
- **Weapon Wheel Mouse Selection & Click Fixes:**
  - Read authoritative `FocusController` selection outside the `fwuiManager` lock and prevent shared parents from poisoning `tab_focus` fallback.
  - Sync mouse hover to native focus only on pointer motion, capture LMB clicks without blocking PengVIn's native cursor/scroll cycling, fix 1-frame activation lag drops, and strengthen monochrome/color selection contrast.
- **Per-Meter Dynamic Vitals & Non-Overlapping Placement:**
  - Split `show_vitals` into independent `show_health`, `show_armor`, `show_focus`, and `show_stamina` flags (keeping `show_vitals_dynamic` compatible and exposing per-meter flags to Luau `ctx.hud`).
  - Hid empty `0%` armor bars, idle focus bars, minor `199/200` HP pins, and full-stamina jogging triggers.
  - Moved unmodified default vitals flush to the right of the minimap, bottom-aligned with dynamic radar tracking and bottom-up compaction.
- **Coastal Wayfinding Stock UI Redesign (Waves 1–4):**
  - Unified editorial design language across Pause, Settings, PengVIn options, Save/Load, Help, Alert, Photo Studio, Radio, Vehicle Panel, Weapon Hotbar, and `Shift+F8` HUD Studio Editor.
- **Docs & Packaging:**
  - Added `docs/LUAU_COOKBOOK.md`, refreshed store banner and screenshots, updated `scripts/preflight.sh` and `scripts/package_release.sh --addons`.

## v0.2.0

### Editor, packs and gallery

- The minimap selection frame now uses the live map bounds (live-verified at 16:9 `2560×1440`; unit-tested at 16:9 and 21:9, with live 21:9 and in-vehicle radar checks still pending).
- Luau wheel hooks can read `ctx.wheel.color_icons` when the `wheel_color_icons` setting changes.
- `viui-showcase` v0.1.10 and `survival-cross` v0.2.12 support white silhouettes and full-color native icons. Switch live with `mod.viui.weapon icons <mono|color|toggle>`.
- The [gallery](README.md) has 15 verified captures (8 Stock + 7 Showcase). New views show in-vehicle quick select, the Vehicle Control Panel and the Ink & Blade Pause Command Hub. The Command Hub is the fourth Launcher preview.
- `Shift+F8` toggles the HUD Layout & Theme Editor. Use `Shift+F9` for the Vehicle Control Panel, `F10` for the PC Radio Interface and `Shift+F10` for the PC Weapon Hotbar. Set HUD visibility (`Dynamic`, `Always On` or `Off`) in the Pause Command Center or PengVIn Mod Options.
- Tap `Tab` to draw or holster. Hold it for the wheel, where `R` switches Weapons/Items and `E` activates an item or takes an ammo pack in trunk context. Use `Esc` to open Pause, go back or close. Switch theme packs from Pause pack controls or `mod.viui.pack <id>`. Use `Q` / `E` for tabs or stations, arrow keys to navigate or adjust, `Enter` to confirm and `Delete` to remove a selected save (direct in scripted menus; button uses confirmation). Press `X` for in-vehicle quick select.

### Highlights
- **Independent Modular HUD Widgets:** Split legacy `hud_vitals` into 4 completely independent, movable, resizable, and toggleable bars: `hud_health`, `hud_armor`, `hud_focus`, and `hud_stamina` (with automatic backward-compatible `layout.toml` migration).
- **Full Standalone Menu Replacement (`11/11` transition hooks):** Seamless zero-flash transition curtain, bounded in-menu streaming warm-pinning, instant local `Game` tab, unified `Help` / `Save/Load` / `Settings` / `PengVIn` / `Alert` / `Photo Studio` screens, and one-click `Stock UI` fallback. Zero dependency on any external menu-mouse mod.
- **Universal Keyboard Navigation (`Q`/`E` + Arrow Keys):** Consistent `[Q]` / `[E]` tab switching and full `Up` / `Down` / `Left` / `Right` / `Enter` / `Esc` navigation across every built-in Stock screen and via `ctx.keys` for Luau packs.
- **Custom Radio Interface (`on_render_radio`):** Full Luau radio hook exposing `ctx.radio` (live stations, active state, track progress, favorites), `d.radio_logo(...)`, and validated `viui.actions.radio_*` controls with Stock `RadioPanel` fallback.
- **All-in-One Flagship Pack (`viui-showcase`):** Combines the Ink & Blade menus, Survival Cross weapon/item/trunk cross & minimal HUD, and a neon/retro-modern car stereo Radio Deck into one self-contained hot-reloadable pack (while keeping `ink-blade` and `survival-cross` as focused examples).
- **Incremental Asset & Font Prewarming:** Bounded per-frame prewarming of pack PNGs, bundled TTF fonts, SVG icons, and sliced/UV canvas textures before menus open.
- **Minimap Inner Target Frame:** Verified `fwuiMinimap` inner target frame geometry with rounded `VignetteMask` corner insets and clean `Brackets` / `DoubleBevel` / `NeonGlow` styles.
