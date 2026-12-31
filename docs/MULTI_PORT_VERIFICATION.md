# Port Build Testing Workflow

| Port | Status | Remaining Gate |
| --- | --- | --- |
| PengVIn Linux | Reference backend (Track A `v0.4.0` gate) | Close `ca5c077`, Wave 3 failures, and `v0.4.0` live DP-2 verification before pushing |
| Mock-VISE Linux | Automated offline harness (35 tests passing) | No live title, window, GPU, or physical input in this harness |
| Larp More Better (LMB) Windows/Proton | Active Windows/Proton target (Track B) | Blocked on **Gate 0** (real `viui-host-vise` title bridge) and **Gate 1** (bare non-flashing stability) |
| Future Ports | Deferred | Do not introduce until the LMB 4-gate workflow passes end-to-end |

## Build & Artifact Standard

- Build `viui-host-vise` off the root NVMe with:
  ```bash
  CARGO_TARGET_DIR=/mnt/mp600/cargo-targets/viui-vise \
    nice -n 19 ionice -c 3 cargo build --release --offline --locked -j 4 \
    -p viui-host-vise --target x86_64-pc-windows-msvc
  ```
- Package the resulting DLL as `viui.asi` and stage `packs/` beside it. Writable settings and legacy packs live under `data/`.
- Inspect PE exports with `llvm-objdump` and require **exact** 3 exports only: `vise_plugin_start_early`, `vise_plugin_init`, and `vise_plugin_shutdown`.
- Run `./scripts/preflight.sh` from the repository root to verify portable dependency trees (zero `pengvin-mod` references in `viui-core`, `viui-host-vise`, or `viui-sdk --no-default-features`).

## 4-Gate Reusable Build Testing Workflow

Apply these gates strictly in order for **Larp More Better (LMB)** first, then reuse the exact same procedure for any future port once LMB passes.

### Gate 0 — Backend Readiness (No Live Launch While Stubbed)
- Do **not** launch live in-game verification while `ViseBackend::exists()`, `call_win64()`, `run_guarded()`, `title_tls_block()`, or script-fiber readiness remain stubbed or hardcoded to fail/`false`.
- Verify all required unit/mock tests pass offline before staging `viui.asi`.

### Gate 1 — Bare Port Stability (VIUI Unloaded)
- Boot the port **without** `viui.asi` first.
- Match known-good GPU/Proton launch flags for the host machine. For LMB on AMD RX 9070 under Proton, cross-check `larpcity-local-perf` env vars (`LARP_AMD_GLASS_PREPASS=1`, `LARP_AMD_SAFE_WAVE32=1`, `LARP_PIPELINE_HOLD=drawn`, `LARP_PIPELINE_WAIT_MS=8`, `LARP_PC_DSTORAGE=0`) and native `d3dcompiler_47.dll`.
- Confirm:
  - zero black/white flashing during pipeline compilation and intro playback,
  - true windowed `1280×720` positioned on lower `DP-2` (`3032, 1360`),
  - zero blocking download/setup dialogs,
  - smooth load into real on-foot gameplay.
- Do not proceed to Gate 2 until bare stability is confirmed.

### Gate 2 — Plugin Load & Image Match
- Stage `viui.asi` and `packs/` beside the port executable and launch with VISE.
- Confirm:
  - matched `1.0.2.1` target image and COFF timestamp `1794606036` (reject mismatched fixtures before any hook or callback registration),
  - plugin load/unload/reload completes cleanly with zero hook or callback errors,
  - `vise.log` reports zero panics, faults, or unexpected hook rejections.

### Gate 3 — Visual Pre-Flight + Single-Shot Behavioral Pass
- **Pre-flight screenshot FIRST:** Before sending any input, capture 1 low-resolution screenshot confirming true windowed `1280×720` on lower `DP-2`, zero flashing, real on-foot gameplay loaded (not title/loading/cutscene), and zero blocking dialogs or port hotkey/menu collisions.
- **Abort on first anomaly:** If the pre-flight screenshot fails any condition, abort the run immediately and diagnose root cause instead of thrashing launches.
- Once pre-flight passes, execute one batched behavioral pass verifying:
  - live populated HUD state (vitals, weapons, minimap — not empty/stubbed fallback),
  - `Shift+F8` HUD Studio Editor open/close and drag/toggle responsiveness,
  - `Insert` VISE overlay yield/resume without stale input,
  - enabled stock-screen replacements (navigation, selection, confirm/cancel, `Esc` dismissal),
  - addon pack switching (`ink-blade`, `survival-cross`, template) and hot-reload/canvas retirement,
  - cursor balance on `Esc`, focus loss, timeout, disable, and unload,
  - clean `rc=0` exit with zero faults, reentry after shutdown, stuck capture, or growing GPU resources.

## Record Per Run

Record port version, OS/Proton version, exact launch env flags, title identity, logs, screenshots, and before/after native state for each gate run. A release build or loading-screen capture never establishes live parity.
