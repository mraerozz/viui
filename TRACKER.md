# VIUI — Open Bugs & Roadmap

Last updated: 2026-12-31 (v0.4.0-dev)

See [VISION.md](./VISION.md) for the project's core engineering standard and screenshot-verified Definition of Done.
This tracker lists **only open bugs, active milestones, and planned features**. Completed items are removed as they are verified and committed.

---

## 1. Shipped in v0.3.0 (Framework Core + Standalone Addons)

- [x] **Coastal Wayfinding Stock UI Redesign (Waves 1–4):** Unified editorial design language across Pause, Game, Settings, PengVIn options, Save/Load, Help, Alert, Photo Studio, Radio, Vehicle Panel, Weapon Hotbar, HUD widgets, and `Shift+F8` HUD Studio Editor.
- [x] **Framework-First Core + Standalone Addon Packs (`requires = ["viui"]`):** Slimmed core `libviui.so` (5 built-in presets + core assets) and extracted **VIUI Pack — Ink & Blade** (`viui-pack-ink-blade`) and **VIUI Pack — Survival Cross** (`viui-pack-survival-cross`) into standalone pure-Rust PengVIn addon mods with dedicated repositories, plus `addons/viui-pack-template` for community creators.
- [x] **Per-Meter Dynamic Vitals & Non-Overlapping Placement:** Independent `show_health`, `show_armor`, `show_focus`, and `show_stamina` flags (`ctx.hud`), no empty `0%` armor or idle focus bars, and bottom-aligned placement flush right of the minimap.
- [x] **Weapon Wheel Mouse Highlighting & Click Fixes:** Authoritative `FocusController` selection outside the `fwuiManager` lock, motion-synced hover-to-focus, reliable click/tab activation, and stronger selection contrast.

---

## 2. Open Bugs & Active Verification

- [ ] **v0.3.1 Wave 1 live verification** — Check Save/Load modal ownership, radar resizing, addon switching and canvas release, and wheel Accept results. `mod.viui.wheel_probe` reports reflected descriptors and quick-select state. Managed values remain deferred pending a verified script context and result callback.

See [VISION.md](./VISION.md) Standard #4: **Built-In Rust Stock core must be complete for every screen/modal first**, with standalone Luau addon mods (`viui-pack-ink-blade`, `viui-pack-survival-cross`) layered on top over the same ViewModels and actions.

- [x] **v0.3.1 Polish Wave 1 & 2 (live-verified on DP-2 `1280×720`, 2026-12-30):**
  - **Items wheel `can_accept` & click activation:** Captured live `USE [E]` / `PUT ON [E]` event (`RVA 0x1b96760`, channel `0x2c790e9c`, kind `0xb841988c`, index `0`, message `0x6281a577`, extra `0`, gated by `ActionTable` `0xCA856CEC`). Clicking `Cigarettes` on the custom Items wheel reports `can_accept: true` and immediately triggers the native smoking animation live. Added bounded 12-frame 1-shot pending unfocused-slot activation and checked `invoke_accept` return value (`ret != 0`).
  - **Minimap active-radar scaling (`16:9`):** Separated pre-layout native radar classification from transformed bounds (`scale 1.5×`, `w=0.3258` stays `expanded=false` with vitals cleanly flush right), accepted valid 2× expanded transformed bounds up to screen edges, captured live corner-resize origin dimensions, and fixed the Scaleform fallback pivot formula.
  - **Pack switching & GPU cleanup:** Preserved dirty editor state during late addon registration scans, always persisted explicit fallback selection, logged persistence failures, and drained pending GPU canvases unconditionally on scriptless packs. Verified `pack_ids` cleanly lists both standalone addons (`ink-blade`, `survival-cross`) with zero errors and stale `viui-showcase` removed.
  - **Save/Load single modal owner (`ink-blade`):** Removed Ink & Blade's duplicate scripted delete confirmation, required `selected ~= nil` on both Delete and primary buttons, and blocked physical `Enter` bypass during confirmation modals. (Static + unit-tested; interactive live Delete-click→Cancel check over `ink-blade` remains open.)
- [x] **Save/Load interactive Delete-click → Cancel live check (DP-2 `1280×720`, 2026-12-31):** Verified live on `ink-blade` manual Slot 02 (`phys=10`): clicking Ink's Delete button opens strictly 1 host `DELETE SAVE` confirmation modal (`Cancel` / `Delete`, zero duplicate scripted modal), and `Esc` cancels cleanly with all 15 slots intact.
- [ ] **Wave 3 live verification** — `Settings` (8 localized tabs + stepper mutation/reversal + `Back`), `PengVIn` options (11 items + scroll + `Back`), `Help` (8 categories + inline icons/keycaps), independent vital toggles, `survival-cross` (`263` frames, 0 errors), `ink-blade` (`244` frames, 0 errors), `22` cached radio logos, and Weapons/Items wheels are live-verified on DP-2 `1280×720`. Remaining: in-vehicle Quick Select / boost / sub-item cycling, Photo row adjustment readback, and controller-free wheel Accept checks.
- [ ] **Wave 1 live verification** — Check native Back after Resume rejection, localized Settings tabs, hold and multi-button alerts, Help icons, Photo focus and physical exit, and radio replay. Use opt-in `viui.trace` to verify episode bindings and carousel station hashes before associating captured logos with stations.
- [ ] **Phase B-2/B-3 live verification** — Verify Stock and in-car quick select at 16:9 and 21:9. Check hold/release, scrolling and logo clipping, control and playback changes, episode navigation, dismissal, native restoration and on-foot wheel handoff. Confirm X clicks, scroll routing and input release across pages, F10 handoff, R deck cycling, Q/E tuning, station-specific skips and vehicle actions, circular logo recapture and refresh, and spectrum movement with audible, muted and paused playback.
- [ ] **Phase 1B live verification** — Check keyboard navigation and single-frame Luau key edges across menus and Radio, both Stock Game entry paths, in-car quick-select diagnostics and headlight cycling.
- [ ] **Phase 1 live verification** — Check independent health, armor, focus and stamina controls in Shift+F8, migrated layouts, Luau radio actions and Stock radio fallback in gameplay.
- [ ] **P2 PengVIn Enum Display Strings (optional host API follow-up):**
  - VIUI stays 100% standalone/stock-PengVIn compatible (256-choice cap lift, scoped live-value label cache, and consistent Rust/Luau `value_label()` fallback shipped). Full human-readable labels for unbound/virtualized PengVIn enum steppers await an optional read-only `pengvin-mod` host API exposing PengVIn's option resolver (with graceful fallback on stock hosts, parallel to Save/Load preview thumbnails).
- [ ] **P2 Save/Load Optional Thumbnail (Wave 2b follow-up):**
  - Wave 2b auto-refresh, Stock Save/Load UI (`custom_saveload.rs`), and 3-card ESC hub direct `Save Game`/`Load Game`/`New Game` are live-verified.
  - Optional preview thumbnail: reflected property is `Texture` (`0x5AAE9029`) at row `+0x58` (not `TextureName` `0xB47611A3`); requires a host texture-bridge API extension.
- [ ] **P2 Prompts Bar Multi-Prompt Hands-On Check:** Static data-loss fixes, keycaps 192–205, bounded upward-wrapping pill layout, and pointer-free `prompts_dump` diagnostics are shipped and unit-tested. Live in-world verification of `WEAR STYLE (1/2)`, `DROP`, `STOW LONGARMS`, and `TAKE AMMO PACK` keycap pairings alongside `Put On [E]` remains pending.

---

## 3. Roadmap

### Phase 2 — Luau Scripting Runtime & Ecosystem

**VISE Compatibility & Multi-Port Support**
- [x] **Part 1 — Event-bus interop.** The `viui-sdk` registration, state and focus events support bridge clients without a direct VISE dependency. Live handoff verification remains open in Section 4.
- [ ] **Part 2 — Port backends.** Phase 4 tracks the shared core, PengVIn reference backend, VISE host and verification for each port.

### Phase 3 — Minimap & Addon Polish
- [ ] Verify Shift+F8 gizmo alignment with the live minimap target at 1280×720, 2560×1440, and 3440×1440 (normal, expanded, and after editor moves/scaling) while moving/in-vehicle. (`1280×720` normal `[1.0, 1.0, 1.0, 0.9125]` and moved/scaled `[1.0, 1.0, 1.0, 1.0]` verified live on DP-2, 2026-12-31; `2560×1440`, `3440×1440`, and moving/in-vehicle checks remain open.)
- [x] Measure any remaining Pause `first_draw_to_render_ms` gap after `ink_mist`/`brush_*` canvas prewarming. (Live-measured **`22 ms`** on DP-2 `1280×720`, 2026-12-31.)

### Phase 4 — VISE Compatibility & Multi-Port Support, Part 2
Because PengVIn, **Vodka** (Vodka / Vodka Continued), **LARP More Better**, and other community ports run the same underlying `1.0.2.1` title binary, VIUI's reverse-engineered `fwui` ViewModel bindings, RVAs, prologue-checked detours, native hashes, Coastal Wayfinding stock UI, and Luau pack ecosystem can be shared 1:1 once host-specific glue is isolated behind a thin port backend.
- [ ] **Decouple Host ABI (`viui-core` + `HostBackend` trait):** Extract port-agnostic UI core, `fwui` ViewModel snapshots/actions, `1.0.2.1` RVA/native logic, and the Luau runtime from direct `pengvin-mod` coupling into a trait boundary covering lifecycle/config/console/paths, 2D overlay & canvas/mesh drawing, input & cursor capture, base-relative memory/`title_timestamp`/detours/Win64 natives, `viui-sdk` event bus, and hotkeys.
- [ ] **Zero-Regression Reference Backend (`viui-host-pengvin`):** Keep Linux `x86_64` `libviui.so` (strictly exporting `pengvin_mod_entry`, offline `--locked` workspace build) as the first-class PengVIn backend with identical behavior for existing users and addons.
- [ ] **Unified Windows Backend via VISE ABI 1.11+ (`viui-host-vise` `.asi`):** Rather than maintaining separate from-scratch D3D12/native-invoker loaders for each Windows port, target **VISE** (ABI 1.11+), which already runs across **Vodka, LARP More Better / LarpCity, Darner, Clancy, Vesper, and VIctory** and provides `target_image`, `vise_plugin_start_early_fn`, prologue-checked Win64 `register_hook`, script-thread `invoke_native`/`register_script`, matching `subscribe_event`/`emit_event` (`128B`/`32 KiB`), `register_key`, and `register_hud` (`Dx12OverlayHost` with `draw_rect`, `draw_rect_gradient`, `push_clip_rect`/`pop_clip_rect`, `create_canvas`/`update_canvas`/`draw_canvas`, `draw_game_backdrop`).
  - Close the remaining 2 gaps for full VIUI parity: (1) pointer/mouse/wheel/cursor capture (Win32/WndProc shim or additive VISE ABI 1.12 `register_mouse` + capture), and (2) arbitrary textured triangle meshes (RGBA canvas rasterization or optional `draw_mesh` extension).
  - Resolve the `GET_VEHICLE_PED_IS_USING` cell-count discrepancy (`3` vs `2`) before sharing title-side audio/radio services with standalone `speed-radio`.
- [ ] **Port-Agnostic Luau Addon Packs:** Keep standalone packs (`viui-pack-ink-blade`, `viui-pack-survival-cross`, `viui-pack-template`, and community packs) 100% portable with zero script or asset changes across PengVIn and all VISE-supported Windows ports — supporting both event-bus registration and direct drop-in `packs/` folder discovery.
- [ ] **Per-Port Verification Matrix:** Define and pass a smoke + behavioral checklist per target (PengVIn Linux, Vodka Windows/Proton, LARP Windows/Proton: clean load/unload, zero overlay conflict, verified `1.0.2.1` title-build gate, input capture/release, clean exit) before marking a port tier supported.

---

## 4. Backlog
- [x] **v0.4.0 Framework Features (static + unit-tested, pending live DP-2 pass):**
  - **Radio Library & Custom Playlists Luau API (`crates/viui/src/radio_library.rs`, `state.rs`, `luau_runtime.rs`):** Versioned `radio_library.toml` keyed by `(station_hash, category_hash, track_sound_hash)` beside `radio_favorites.toml`, non-destructive `play_saved_radio_track`, `PlaylistController` state machine (`Idle`/`Tuning`/`Reconstructing`/`Playing`/`Failed`), 6 frozen `ctx.radio` fields, 11 validated `viui.actions.radio_*` commands, and `mod.viui.radio fav_song|play_song|library` diagnostics. Stock F10 includes song favorites and playlist controls. The in-car Radio tab and the unbound `favorite_radio_song` action also toggle the current song. Live interaction and layout checks remain pending.
  - **`viui-sdk` State/Panel Interop (`crates/viui-sdk/src/lib.rs`, `layout.rs`, `hud_widgets.rs`, `lib.rs`):** Additive `STATE_SCHEMA_VERSION = 1` topics (`viui:state_query`, `viui:state_reply`, `viui:state_changed`, `viui:unregister_panel`) with 32 KiB cap, coalesced monotonic revisions, lock-free emission, and idempotent panel removal with modal cleanup (zero `vise` dependency).
  - **Event bus hardening:** Registrations enforce the 32 KiB wire limit and validate identifiers. The host accepts 64 queries per frame and broadcasts `viui:focus_changed` at startup, on capture or owner changes, and with each state reply. Live handoff verification remains pending.
  - **Keypad diagnostic (`mod.viui.keypad_probe`):** Read-only dump of all active `ActionTable` hashes, scene roots, and Scaleform movies to support future keypad/ATM capture.
- [ ] **Direct Keyboard Number Input for In-World Keypads.** Implemented and unit-tested in `crates/viui/src/keypad_input.rs`. Top-row and numpad digits plus Backspace use the live `Story000` selection and `MINIGAME_ACTION` edge. Enter and Esc stay native. Pending live DP-2 verification with `mod.viui.key` and `mod.viui.keypad_input status` for repeated digits, deletion, highlight and PIN changes, queue mutations, Rico and hotbar suppression, focus handoff and native dismissal.
- [x] **Standalone Mod Polish:** Long-list scrolling fixes shipped & unit-tested in `pengvin-menu-mouse` (`257ab3e`), deployed and live-verified loading cleanly alongside VIUI on DP-2 (`1280×720`, 2026-12-31) with clean `pause off`/`pause on` focus handoff and zero conflicts.
