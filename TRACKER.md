# VIUI — Open Bugs & Roadmap

Last updated: 2026-12-31 (v0.4.0-dev)

See [VISION.md](./VISION.md) for the project's core engineering standard and screenshot-verified Definition of Done.
This tracker is a binary-gated ledger: an item is marked `[x]` **only** after live behavioral and visual verification succeeds with zero failures and zero required skips.

---

## 1. Shipped Baseline (v0.3.0 + Verified v0.3.1 Polish)

- [x] **Coastal Wayfinding Stock UI Redesign (Waves 1–4):** Unified editorial design language across Pause, Game, Settings, PengVIn options, Save/Load, Help, Alert, Photo Studio, Radio, Vehicle Panel, Weapon Hotbar, HUD widgets, and `Shift+F8` HUD Studio Editor.
- [x] **Framework-First Core + Standalone Addon Packs (`requires = ["viui"]`):** Core `libviui.so` (5 built-in presets + core assets) with **VIUI Pack — Ink & Blade** (`viui-pack-ink-blade`) and **VIUI Pack — Survival Cross** (`viui-pack-survival-cross`) as standalone pure-Rust PengVIn addon mods, plus `addons/viui-pack-template`.
- [x] **Per-Meter Dynamic Vitals & Non-Overlapping Placement:** Independent `show_health`, `show_armor`, `show_focus`, and `show_stamina` flags (`ctx.hud`), no empty `0%` armor or idle focus bars, and bottom-aligned placement flush right of the minimap.
- [x] **Weapon Wheel Mouse Highlighting & Click Fixes:** Authoritative `FocusController` selection outside the `fwuiManager` lock, motion-synced hover-to-focus, reliable click/tab activation, and stronger selection contrast.
- [x] **Verified v0.3.1 Polish & Sibling Mod Fixes:**
  - Items wheel `can_accept` & click activation (`Cigarettes` live smoking animation trigger; bounded 12-frame pending unfocused-slot activation).
  - Minimap active-radar scaling (`16:9`, `1280×720` normal & moved/scaled `Shift+F8` gizmo alignment).
  - Pack switching & unconditional GPU canvas drain on scriptless packs.
  - Save/Load single host modal owner on `ink-blade` (`1072c97`): clicking Delete opens strictly 1 host `DELETE SAVE` modal; `Esc` cancels cleanly with all 15 slots intact.
  - `pengvin-speed-radio @ f749728`: 3-cell `GET_VEHICLE_PED_IS_USING` fix and native ABI audit (deployed & verified loading/hooking).
  - `pengvin-menu-mouse @ 87b7dca`: cursor-owner leak fix on focus yield to VIUI (deployed; kept `menu-mouse = false` in `state.toml` per user request).
  - Pause `first_draw_to_render_ms` gap measured at `22 ms` on DP-2 `1280×720` after canvas prewarming.

---

## 2. Track A: PengVIn `v0.4.0` Release Gate (Priority #1 — Ship & Push First)

- [ ] **Live DP-2 (`1280×720`) verification of `ca5c077` (currently deployed, unverified):**
  1. **X-menu radio click selector:** Clicking non-centered stations and the Radio tab moves both native station audio/state and the visible carousel selector box (`fwuiList::ShiftCarousel`).
  2. **Save Game `Esc` exit:** Pause -> Save Game -> `Esc` returns cleanly with zero vanilla UI flash and zero multi-second stall/timeout.
  3. **Redesigned Money HUD widget:** Capture at `MediaResolution: "medium"` for visual sign-off (layout, hierarchy, contrast).
  4. **Direct keyboard keypad input (`keypad_input.rs`):** Verify `0`–`9`, Numpad `0`–`9`, `Backspace` delete, `C` clear-all (button `11`), native `Enter`/`Esc`, zero mouse/camera lock after exit, and unobtrusive borderless controls legend visual sign-off.
- [ ] **Diagnose & close Wave 3 PengVIn failures (`wave3_results.json`: `pass=1, fail=3, skip=2`):**
  - `editorial` pause timing (`TimeoutError: Pause timing`)
  - `pengvin` options list scroll (`AssertionError: no visible scroll`)
  - `photo` row adjustment readback (`TimeoutError: photo adjustment`)
  - `load_cancel` restoration (`TimeoutError: Load restored`)
  - `Items` wheel focus (`TimeoutError: Items focus`)
  - Separate test-harness bugs from any `359d729` (`viui-core` extraction) regression and fix real bugs first.
- [ ] **Live DP-2 (`1280×720`) verification of `v0.4.0` features (currently static/unit-tested only):**
  - **Radio Library & Custom Playlists** (`radio_library.toml`, `PlaylistController`, F10 favorites/playlists tabs, in-car Radio tab toggle, `favorite_radio_song` action, replay/retuning guard via `IS_RADIO_RETUNING`).
  - **`viui-sdk` state/panel/focus interop** (`STATE_SCHEMA_VERSION = 1`, `viui:state_query`/`state_reply`/`state_changed`/`unregister_panel`, `viui:focus_changed`, 32 KiB event-bus caps).
  - **In-vehicle Quick Select & Radio/HUD controls** (in-vehicle Quick Select, boost, sub-item cycling, headlights, F10 handoff, Q/E tuning, R deck cycling, circular logo refresh, spectrum movement).
  - **Standalone addon parity** (`ink-blade`, `survival-cross`) over refactored `viui-core` (`359d729`) with zero errors and clean pack switching.
- [ ] **Fix `/tmp/viui_*` unit-test leaks:** Ensure `viui-core` tests clean up all temp files/dirs via RAII (`Drop`) on every `cargo test` run.
- [ ] **Release & push `v0.4.0`:** Bump `version = "0.4.0"` across repo and deployed `mod.toml` (keeping repo `enabled = false`), pass `./scripts/preflight.sh`, get explicit user visual + behavioral sign-off, and push `viui`, `viui-pack-ink-blade`, and `pengvin-menu-mouse`.

---

## 3. Track B: Larp More Better (LMB) + VISE Port Workflow (Priority #2 — After PengVIn `v0.4.0` Ships)

- [x] **Architecture & skeleton (`359d729` + `f734c9a`):** `viui-core` extracted behind `HostBackend` with zero `pengvin-mod` dependency; `crates/viui-host-vise` cross-compiles to x64 `viui.asi` (exact 3 VISE entrypoints) and passes 35 Linux mock tests.
- [ ] **Implement real Windows x64 title bridge in `crates/viui-host-vise` BEFORE any further LMB live testing:**
  - Back `ViseBackend::exists(hash)` with real native availability instead of returning `false` (unblocks 175 `state.rs` native calls).
  - Implement in-process Windows x64 `call_win64` + C/SEH (`__try`/`__except`) `run_guarded` + statically verified `title_tls_block` (unblocks 106 ViewModel/action calls).
  - Replace hardcoded `false` script-fiber readiness with real gameplay/player readiness.
  - Audit Win32 subclass + XInput suppression and `UpdateColor` gating on VISE 1.11, and document the minimal list (if any) requiring upstream VISE 1.12+.
  - Guard default VIUI hotkeys against LMB built-in menu bindings.
- [ ] **Establish repeatable LMB testing workflow ([docs/MULTI_PORT_VERIFICATION.md](./docs/MULTI_PORT_VERIFICATION.md)):**
  - First achieve non-flashing, true windowed `1280×720` on lower `DP-2` with bare LMB (VIUI unloaded, diffing known-good AMD RX 9070 flags from `larpcity-local-perf`).
  - Then execute the 4-gate build verification pass with `viui.asi` (visual pre-flight screenshot first, then single-shot behavioral checks, pack switching, `Esc` cursor balance, and clean `rc=0` exit).
  - Other Windows/Proton builds stay deferred until the LMB workflow is proven end-to-end.

---

## 4. Track C: Deferred to `v0.4.1`+ (Out of `v0.4.0` Scope)

- [ ] `2560×1440` and `3440×1440` + moving/in-vehicle `Shift+F8` minimap gizmo alignment (`1280×720` normal & moved/scaled already verified).
- [ ] P2 Prompts Bar multi-prompt hands-on live check (`WEAR STYLE (1/2)`, `DROP`, `STOW LONGARMS`, `TAKE AMMO PACK`, `PUT ON`).
- [ ] P2 Optional host API follow-ups: PengVIn enum display strings resolver and Save/Load preview thumbnail texture bridge (`Texture` `0x5AAE9029` at row `+0x58`).
- [ ] Additional Windows/Proton builds beyond LMB (introduced only after the LMB build-testing workflow is established).
