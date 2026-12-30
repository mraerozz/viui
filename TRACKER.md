# VIUI — Open Bugs & Roadmap

Last updated: 2026-12-30 (v0.3.0)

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

See [VISION.md](./VISION.md) Standard #4: **Built-In Rust Stock core must be complete for every screen/modal first**, with standalone Luau addon mods (`viui-pack-ink-blade`, `viui-pack-survival-cross`) layered on top over the same ViewModels and actions.

- [ ] **Items wheel `can_accept` investigation:** During live DP-2 testing, `Cigarettes` displayed `USE [E]` in the native prompts bar while `can_accept` reported `false` in the `quick_select` snapshot. Check whether clicking/activating specific consumable items still triggers reliably.
- [ ] **PR #438 interactive Save/Load delete guard check** — Checked 1.0.2.1 hook installation (including `SetViewport`/`UpdateColor` over host inline hooks), `radio_level_hooked`, `timecycle_hooked`, `postfx_hooked`, and clean `rc=0` exit are live-verified with zero warnings. Still pending live: triggering the host delete dialog over scripted Save/Load (Escape, mouse cancel, and explicit confirmation on a disposable save slot) and disabled-at-startup verification.
- [ ] **Wave 3 live verification** — Verify controller-free wheel focus and Accept, tab and health events, vehicle focus flags, carousel selection, known-station tuning, primary actions, Game drawer readback and Photo adjustments. Boost, sub-item cycling and unmapped Photo commands require physical input.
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
- [ ] Optional VISE interop over `viui-sdk` / `vise-bridge`.

### Phase 3 — Minimap & Addon Polish
- [ ] Verify Shift+F8 gizmo alignment with the live minimap target at 1280×720, 2560×1440, and 3440×1440 (normal, expanded, and after editor moves/scaling) while moving/in-vehicle.
- [ ] Measure any remaining Pause `first_draw_to_render_ms` gap after `ink_mist`/`brush_*` canvas prewarming.

---

## 4. Backlog
- [ ] **Radio Song Favorites & Custom Playlists:** Favorite the currently playing track for direct playback / custom playlists.
- [ ] **Dynamic Car Radio Volume by Vehicle Speed:** Scale ambient/radio loudness smoothly with driving speed.
- [ ] **Direct Keyboard Number Input for In-World Keypads:** Type digits `0–9` / Numpad directly into PIN keypads.
- [ ] **Standalone Mod Polish:** Long-list scrolling polish in `menu-mouse`; coordinate exclusive focus handoff when both `menu-mouse` and VIUI are active.
