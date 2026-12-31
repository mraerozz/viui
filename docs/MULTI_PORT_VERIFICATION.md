# Multi-port verification

| Port | Evidence | Remaining gate |
| --- | --- | --- |
| PengVIn Linux | Live DP-2 baseline before extraction, including the 1280×720 polish pass | Repeat the checklist after Wave 4A with the reference adapter |
| Mock-VISE Linux | Automated Rust tests pass against recording C tables, a relocated image and the real shared core | No live title, window, GPU or physical input in this harness |
| Vodka Windows/Proton | x64 adapter cross-compiled, exports inspected | [ ] Boot and complete every check below on this port |
| LARP More Better Windows/Proton | Same adapter artifact | [ ] Boot and complete every check below on this port |

## Automated checks

Run `./scripts/preflight.sh` from the repository root. The isolated `viui-core` and `viui-host-vise` tests cover ABI offsets, lifecycle rollback and reinit, callback ownership, native cells, checked hooks, event limits and reentry, input arbitration, raster pixels, device recovery and unchanged Luau packs. Each portable tree must exclude the reference host dependency.

The Windows release cross-build used Rust 1.98.1, the cached Windows SDK, clang-cl with C++ exceptions enabled and lld-link. Build `viui-host-vise` for `x86_64-pc-windows-msvc` and package the DLL as `viui.asi`. Expect exactly `vise_plugin_start_early`, `vise_plugin_init` and `vise_plugin_shutdown`. Put `packs/` beside the plugin. Writable settings and legacy packs use `data/`.

## Live checklist for each port

Record the port version, OS or Proton version, title identity, logs, screenshots and before/after state for **each** run.

- [ ] Load once, unload and reload. Check the matched `1.0.2.1` image and COFF timestamp `1794606036`. Reject a mismatched fixture before any hook or callback registration.
- [ ] Verify a single HUD with no competing overlays, hidden stock controls or duplicate pages. Open the host menu during a drag. Confirm the overlay yields, then resumes without stale input.
- [ ] Check passive clicks, Shift+F8, single taps, sustained holds, text, wheel fractions, hover and drag after resizing. Verify cursor balance on Escape, focus loss, timeout, disable and unload. Check raw mouse input and gamepad separately.
- [ ] Exercise navigation, selection, continuous adjustment, confirm, cancel and dismissal. Record native state mutations and visually inspect the result. A stuck value, leaked prompt or blocked exit fails the run.
- [ ] Switch between Ink & Blade, Survival Cross, the template and stock. Compare fonts, icons, mesh seams and clipping. Edit and reload a pack, verify registration precedence, state replies and focus changes, then check canvas retirement.
- [ ] Exit cleanly with status zero and no faults, callback reentry after shutdown, stuck capture, remaining hooks or growing GPU resources.

## Limits of this wave

The adapter uses the [VISE 1.11 header](https://raw.githubusercontent.com/letilav0/VISE/main/sdk/include/vise.h) and [public HUD contract](https://github.com/letilav0/VISE/blob/main/docs/abi.md). The optional mouse and mesh tails are proposals requiring minor 12 or later, versioned capabilities, full table lengths and non-null callbacks. ABI 1.11 uses the window subclass and software canvases. Canvas destruction runs only with a valid HUD table. Check host retirement on unload without a final HUD frame.

Keep exclusive replacements disabled pending verified input suppression, player readiness, title TLS, guarded calls, native availability by hash, original-byte access and pre-boot radio register interception. The script fiber reports readiness as false. Optional media services and additive image blending remain unavailable. A release build alone cannot establish live parity.
