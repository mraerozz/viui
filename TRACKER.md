# VIUI — Open Bugs & Roadmap

Last updated: 2026-12-30

See [VISION.md](./VISION.md) for the project's core engineering standard and screenshot-verified Definition of Done.
This tracker lists **only open bugs, active milestones, and planned features**. Completed items are removed as they are verified and committed.

---

## 1. Open Bugs & Active Work (Stock Base Layer First)

See [VISION.md](./VISION.md) Standard #4: **Built-In Rust Stock theme must be complete for every screen/modal first**, with Luau hooks and showcase packs (`ink-blade`, `survival-cross`) layered on top as PoCs.

- [x] **Track B Wave 1 (`editorial` Coastal Wayfinding) — Visual gate PASSED (2026-12-30)** — Fresh-install `editorial` preset, shared `ui_kit.rs` (unified Left Navigation Rail, directional scrim, angled wayfinding bars, keycaps, typography), Pause, Pause→Game, Settings, and GPU-overlay monochrome Bone Quick Select Weapon Wheel (`12.4–16.2:1` icon contrast across all occupied sectors and medicine shortcuts) passed independent visual/UX evaluation (0 P0 / 0 P1). Carried forward as non-blocking P2s: slightly stronger wheel sector dividers, unified `0.58` keycap outline across Pause/Settings captures, and aligning `Free Aim` vs `Off` inspector wording.
- [x] **Track B Wave 2 (PC-First Settings & PengVIn unification) — Visual gate PASSED (2026-12-30)** — Scoped text-focus state machine, strict single-layer `Esc`, `Ctrl+F` search across visited categories with exclusive input focus, sticky section jump chips (`Report`), persistent inspector (`Current` / `Baseline`), exact wide-int roundtrip, session baselines + modified indicator + per-row Revert + sticky `Revert All`, verified PengVIn Mods subpage Back (`0x505F0001`), semantic PengVIn action verbs (`Mark`/`Record`/`Run`) and value fallbacks (`On`/`Auto`/`Intro`), and unified Left Navigation Rail in `custom_pengvin.rs` passed independent visual/UX evaluation (0 P0 / 0 P1). Carried forward as non-blocking P2s: thin dark outline on slider diamond, PengVIn section chip casing normalization, and aligning `Free Aim` vs `Off` inspector wording.
- [x] **Track B Wave 3 (Secondary Screens) — Visual gate PASSED (2026-12-30)** — `custom_saveload.rs` (preserving PR #438 host delete confirmation), `custom_alert.rs` (flat `Stock UI` utility toggle, explicit `Start New Game`/`Cancel` labels, `#77736C` secondary perimeter), `custom_help.rs` (unified Left Navigation Rail, tightened reader measure & paragraph rhythm, untruncated `Reveal HUD` inline keycap), and `custom_photo.rs` (opaque `#85817A` slider tracks at `3.95–4.06:1`, `#34322C` + `3px` Bone focus rule, flat `BONE` active tab, `>= 12px` body text, square toast & outlined keycap footer) passed independent visual/UX re-gate (`0 P0 / 0 P1 / 2 P2`, 430/430 unit tests, 0 warnings). Carried forward as non-blocking P2s: optional input glyphs for unmapped Photo shortcuts and extra contrast headroom above 4.5:1 on inactive slider tracks.
- [x] **Track B Wave 4 (Radio, Vehicle Menus, HUD Widgets, Minimap Alignment & Editor) — Visual gate PASSED (2026-12-30)** — Unified `render.rs`, `radio_panel.rs` (unboxed rows, logos, `*` pin, `1-10 of 22` range, diamond Volume slider), `vehicle_menu.rs`, `vehicle_panel.rs`, `hud_widgets.rs` (`#22211F` track + `1px` `#8E8A82` perimeter at `4.68:1`, HP `7.51:1` / FOC `8.37:1` / STM `14.01:1`, `12px` labels at `14.6:1`, Coastal Wayfinding keycaps), `weapon_panel.rs` hotbar, and `editor.rs` (center dock, non-overlapping short labels, selected-only resize handle, zero vital-outline interference, `12px` untruncated footer instructions) with zero `viui-showcase` Luau pack regression. Passed independent visual/UX closure gate (`0 P0 / 0 P1 / 0 P2` in scope, `run-86763251`, 430/430 unit tests, 0 warnings). Note: on-foot idle radar hiding left the flush minimap frame border code-verified in `theme.rs` (`padding: 0.0`, `border_color: #F2EFE878`).

- [ ] **PR #438 interactive Save/Load delete guard check** — Checked 1.0.2.1 hook installation (including `SetViewport`/`UpdateColor` over host inline hooks), `radio_level_hooked`, `timecycle_hooked`, `postfx_hooked`, and clean `rc=0` exit are live-verified with zero warnings. Still pending live: triggering the host delete dialog over scripted Save/Load (Escape, mouse cancel, and explicit confirmation on a disposable save slot) and disabled-at-startup verification.
- [ ] **Wave 3 live verification** — Verify controller-free wheel focus and Accept, tab and health events, vehicle focus flags, carousel selection, known-station tuning, primary actions, Game drawer readback and Photo adjustments. Boost, sub-item cycling and unmapped Photo commands require physical input.
- [ ] **Wave 1 live verification** — Check native Back after Resume rejection, localized Settings tabs, hold and multi-button alerts, Help icons, Photo focus and physical exit, and radio replay. Use opt-in `viui.trace` to verify episode bindings and carousel station hashes before associating captured logos with stations.
- [ ] **Phase B-2/B-3 live verification** — Verify Stock and showcase 0.1.6 in-car quick select at 16:9 and 21:9. Check hold/release, scrolling and logo clipping, control and playback changes, episode navigation, dismissal, native restoration and on-foot wheel handoff. Confirm X clicks, scroll routing and input release across pages, F10 handoff, R deck cycling, Q/E tuning, station-specific skips and vehicle actions, circular logo recapture and refresh, and spectrum movement with audible, muted and paused playback.
- [ ] **Phase 1B live verification** — Check keyboard navigation and single-frame Luau key edges across menus and Radio, both Stock Game entry paths, in-car quick-select diagnostics and headlight cycling.
- [ ] **Phase 1 live verification** — Check independent health, armor, focus and stamina controls in Shift+F8, migrated layouts, Luau radio actions and Stock radio fallback in gameplay.
- [ ] **P2 PengVIn Enum Display Strings (optional host API follow-up):**
  - VIUI stays 100% standalone/stock-PengVIn compatible (256-choice cap lift, scoped live-value label cache, and consistent Rust/Luau `value_label()` fallback shipped). Full human-readable labels for unbound/virtualized PengVIn enum steppers await an optional read-only `pengvin-mod` host API exposing PengVIn's option resolver (with graceful fallback on stock hosts, parallel to Save/Load preview thumbnails).
- [ ] **P2 Save/Load Optional Thumbnail (Wave 2b follow-up):**
  - Wave 2b auto-refresh, Stock Save/Load UI (`custom_saveload.rs`), and 3-card ESC hub direct `Save Game`/`Load Game`/`New Game` are live-verified.
  - Optional preview thumbnail: reflected property is `Texture` (`0x5AAE9029`) at row `+0x58` (not `TextureName` `0xB47611A3`); requires a host texture-bridge API extension.
- [ ] **P2 Prompts Bar Multi-Prompt Hands-On Check:** Static data-loss fixes, keycaps 192–205, bounded upward-wrapping pill layout, and pointer-free `prompts_dump` diagnostics are shipped and unit-tested. Live in-world verification of `WEAR STYLE (1/2)`, `DROP`, `STOW LONGARMS`, and `TAKE AMMO PACK` keycap pairings alongside `Put On [E]` remains pending.

---

## 2. Roadmap

### Phase 2 — Luau Scripting Runtime & Asset Pipeline
- [ ] Optional VISE interop over `viui-sdk` / `vise-bridge`.

### Phase 3 — Showcase Packs & Minimap Polish
- [x] The [README gallery](README.md) has 15 verified captures (8 Stock + 7 Showcase), including the Ink & Blade Pause Command Hub, in-vehicle quick select (`X`) and Vehicle Control Panel (`Shift+F9`).
- [ ] Verify Shift+F8 gizmo alignment with the live minimap target at 1280×720, 2560×1440, and 3440×1440 (normal, expanded, and after editor moves/scaling) while moving/in-vehicle.
- [ ] Measure any remaining Pause `first_draw_to_render_ms` gap after `ink_mist`/`brush_*` canvas prewarming.

---

## 3. Backlog
- [ ] **Radio Song Favorites & Custom Playlists:** Favorite the currently playing track for direct playback / custom playlists.
- [ ] **Dynamic Car Radio Volume by Vehicle Speed:** Scale ambient/radio loudness smoothly with driving speed.
- [ ] **Direct Keyboard Number Input for In-World Keypads:** Type digits `0–9` / Numpad directly into PIN keypads.
- [ ] **Standalone Mod Polish:** Long-list scrolling polish in `menu-mouse`; coordinate exclusive focus handoff when both `menu-mouse` and VIUI are active.
- [ ] **Public Release Hygiene:** Standalone `viui` + `viui-sdk` crates and pack authoring docs.
