---
description: Engineering, reverse-engineering, token-efficiency, and live-testing workflow rules for VIUI and PengVIn mods.
---

# VIUI Engineering & Orchestration Rules

Always check [VISION.md](./VISION.md) and [TRACKER.md](./TRACKER.md) at the start of a session to follow VIUI's engineering standard, Definition of Done, and current open bugs/milestone priorities, and keep `TRACKER.md` updated when tasks complete.

## 1. Reverse-Engineer Statically First (No Guess-and-Relaunch Loops)
- Before writing hooks, native calls, or layout workarounds, inspect existing verified contracts in `~/Repos/pengvin-local` (`crates/pengvin-runtime/src/native_catalog.rs`, `mods/vise-bridge/sdk/include/vise_game.hpp`, `apps/pengvin/src/pengvin_menu/`, `crates/rico/`, `mods/spotify-radio/`, `mods/villain-wear/`) and disassemble the target RVAs directly from the title binary in **one batched Python `objdump` script**.
- Never guess struct offsets, Win64 calling conventions, or native cell layouts via trial-and-error game boots.
- Every new or modified `const H_*` native hash, `const RVA_*` offset, `natives.invoke(`, or `mem.call_win64(` call **must** have its `1.0.2.1` wrapper disassembled first and carry an adjacent `// ABI verified <addr>: <args/layout>` comment (enforced by `./scripts/check_native_abis.py`).
- Prefer direct engine contracts (`TriggerFlowAction`, `SettingsVM`, `HUD_QUICK_SELECT` / `WeaponWheelRoot`, `RadioManager`, `CMinimap`, `PROMPT_MANAGER`, `ItemDatabase`, `TextLookup`) over fragile input simulation or Scaleform hacks.
- **ViewModel-First Rule (No Heuristic Re-Implementation):** Before building or modifying any custom replacement for a stock game screen (Weapon/Item/Trunk Wheel, ESC Menu, Settings, Radio, HUD widgets), **locate and disassemble the stock screen's own `fwui` ViewModel / controller first** so VIUI (and Luau) binds 1:1 to the engine's live data and actions. Never approximate vanilla slot membership, item filtering, or outfit/loadout lists with hardcoded name-matching (`contains(...)`), arbitrary caps, or manual wardrobe guesses when the engine already computes them.
- **2-Patch Stop Rule:** If any custom UI screen needs a **second** filtering, sorting, or state workaround because it disagrees with vanilla behavior, **stop patching immediately** and disassemble the vanilla screen's own ViewModel / data source instead.
- **Verify Full Call Chains, Not Just Signatures:** Disassembling an ABI signature is never sufficient on its own — trace callers and callees all the way to the actual engine state mutation so wrappers that only stage state for an inactive stock flow or early-return on unchecked fields are never mistaken for direct entrypoints.
- **Zero Synthetic Key-Mashing:** Never drive custom UI navigation, lists, toggles, or adjustable controls with synthetic keyboard-stepping loops. When an initial ViewModel or binding lookup returns null, stop and disassemble the owning controller or databinding layer instead of simulating key presses.

## 2. Native-Grade Custom UI Philosophy
- For major UI redesigns (ESC menu, Settings, Weapon/Item/Trunk wheels, Radio, Vehicle Controls), prefer **hiding the stock Scaleform/`fwui` page** and rendering a **100% custom GPU overlay** bound directly to engine state, rather than trying to shift stock Scaleform pages against hardcoded internal clip masks.
- Always preserve a clean **toggle back to Stock UI** (with theme tinting / layout support) so users who only want subtle adjustments can still use default menus.
- **Strip Vanilla Transition Pacing:** Remove or bypass stock menu fade timers, transition delays, and unnecessary multi-tick polling queues when rendering custom replacements so navigation feels immediate and PC-native rather than a reskin over stock transitions.
- **No Input Hardlocks:** Never trap `Esc` or swallow dismissal input in a custom overlay or modal unless the native dismiss path is verified for every variant of that surface; guard modal responses with a timeout failsafe that restores native input if dismissal does not occur.

## 3. Token-Saving & Model Orchestration Discipline
- **Protect Gemini turns/context first ("Thin Gemini Control & Skeptical Audit, Heavy Multi-Account Codex Offload"):** Never hoard Codex quota at the cost of burning Gemini's limit. If a local read, log analysis, or RE investigation looks like `> 2` Gemini turns, delegate it to a `read-only` Codex worker instead of reading large files/logs into Gemini context.
- Let Codex workers (balanced across configured accounts) handle static x86-64 disassembly, codebase/log investigations, multi-file Rust implementations, build/test loops, and live-verification script authoring.
- Batch parallel file reads, edits, and static disassembly scripts into minimal turns.
- Run **one consolidated live verification session per milestone** instead of relaunching the game after every small edit.
- Keep context lean: rely on `TRACKER.md` across fresh sessions and recommend `/compact` if a thread gets long.
- **One-Shot Batched Live Probes:** Dynamically dump and resolve active `ActionTable`/ViewModel entries inside a single probe script, test both single-frame taps (`frames=1`) and multi-frame holds (`frames=10+`) in the same run, and run independent screen checks (`PengVIn`, `Help`, `Exit`, `Photo`) before stateful subdrawer transitions (`Game`) so one state flag never cascades into a second game launch.
- **Filter Before Reading (Zero Raw Mega-Dumps):** Never read 500+ line raw JSON dumps or large `objdump` outputs directly into conversation context; summarize deltas, changed rows, or target instructions with a short inline Python filter first.
- **Vision Token Discipline:** Read routine pass/fail screenshots with `MediaResolution: "low"` and reserve `"medium"`/`"high"` strictly for fine glyphs, inline icons, or truncation checks.
- **Minimize Hand-Off Churn:** Batch related checks into complete waves rather than micro-probes that trigger repeated plan/execute hand-offs, and recommend `/compact` between major waves.

### Codex CLI Orchestration in VIUI (`codex-cli` skill)
Use the global `codex-cli` skill (`~/.gemini/config/skills/codex-cli/SKILL.md` and `scripts/codex_runner.py`) for Codex delegation. Always pass `--chat-id <CONVERSATION_ID>` and follow `config.json`'s model and `medium`/`high`/`xhigh` effort rubric; the rules below add only VIUI-specific constraints:
- **Heavy Multi-Account Codex Offload (No Pre-Spoon-Feeding in Gemini):** Offload across configured accounts (`default` + `alt` in parallel whenever headroom is healthy): static x86-64 disassembly (`pe_utils.py`/`objdump` against the title binary + `pengvin-local`/`viui-re-wiki` cross-checks), multi-file codebase/log investigations (`--mode read-only`), Rust implementation + in-worktree `./scripts/preflight.sh` build/test fixes (`--worktree`), live-verification script authoring, and optional cross-account `git diff` reviews (`codex_runner.py review` on the second configured account). Give Codex goals, file paths, any *already-verified* contracts/RVAs, and `DONE WHEN:` gates rather than burning Gemini turns pre-reading files. Use `medium` for straightforward clear-spec coding and `high` freely for RE, debugging, and deep audits when multi-account headroom is healthy (`xhigh` for hardest binary/systems tasks).
- **Antigravity/Gemini stays firmly in control and audits every Codex output:** owns ViewModel-First design & architecture, explicit user approval, brief scoping, the **skeptical final acceptance audit** (`WATCHDOG_FLAGS`, `summary.json`, real `git diff` audit checking critical hunks, ABI comments, and invariants alongside any cross-account review, and every `DONE WHEN:` gate), independent `./scripts/preflight.sh`, atomic deploy, live DP-2 verification + screenshots (`MediaResolution: "low"` routine / `"medium"` fine detail), and `git commit`.
- **Required VIUI brief constraints for every worker:** never guess RVAs/ABIs (`// ABI verified <addr>: ...`, checked by `./scripts/check_native_abis.py`), follow the ViewModel-First & 2-Patch Stop Rule, use throttled offline Cargo (`nice -n 19 ionice -c 3 cargo test/build --offline --locked -j 4`, `RUSTFLAGS="-D warnings"`) when compiling/testing in a worktree, and never include personal names/emails or franchise names/acronyms.
- **Workspace isolation & hygiene:** default to `--mode read-only`; use `--worktree` (or an isolated git worktree `--workspace`) for risky or parallel `workspace-write` runs on a dirty VIUI tree; run `codex_runner.py cleanup --chat-id <CONVERSATION_ID>` after verification.
- **Hard VIUI off-limits for Codex workers:** never commit/push, never deploy to `~/.local/share/PengVIn/mods/viui/`, never modify repo `mod.toml` (`enabled = false`), never guess RVAs/ABIs, and never launch PengVIn or call `pengvin console`.

## 4. Build, Deploy & Live Test Constraints
- **Mandatory preflight gate:** Always run `./scripts/preflight.sh` (which enforces `RUSTFLAGS="-D warnings"`, throttled offline `cargo test` + `cargo build --release`, `scripts/check_native_abis.py`, and repo `mod.toml` `enabled = false`) before every commit or deploy.
- **No blind claims:** Never claim a bug is fixed without live `viui.*` console verification (`dev.console_socket = true`) or explicitly labeling the change *unverified*.
- **Behavioral Verification Gate (Never Stop at Screenshots):** Screenshots verify visuals only. Every live verification script must exercise primary interactions and assert real native state mutation (navigation, selection, hold/drag adjustments, confirm/cancel, primary actions, and `Esc` exit). Any unmoved value, non-functional control, or unexpected stock prompt in test output is an automatic failure that blocks shipping.
- **Wait for approval:** Never start editing or executing a proposed plan until the user explicitly approves it.
- **Throttled offline builds:** Always build and test with `nice -n 19 ionice -c 3 cargo test --offline --locked -j 4` and `nice -n 19 ionice -c 3 cargo build --release --offline --locked -j 4`. Target **0 compiler warnings** and all tests passing.
- **Atomic deploys:** Deploy `.so` and `mod.toml` by copying to `*.tmp` then `mv -f` into `~/.local/share/PengVIn/mods/viui/`.
- **Muted, non-intrusive live tests:**
  - **HARD SAFETY GUARD:** Every automated live-test script **must** check `! pgrep -f "pengvin title" >/dev/null` before launching or calling `pengvin console` and abort immediately if a live game session is already running (never attach to or quit the user's active game).
  - Always launch PengVIn with `--precompile off --set audio.mute=true --set title.skip_press_play=true --set dev.keys.menu=3:Enter,8:Enter,13:Enter --set dev.console_socket=true --set display.fullscreen=false --set display.output=1280x720`.
  - Immediately position the game window onto the **lower half of `DP-2` (`3032, 1360`, below the terminal)** via KWin scripting so the user's primary monitor (`DP-3`) and terminal stay undisturbed.
  - Run `pengvin console` inside the sandbox; use `BypassSandbox: true` only for `pengvin run`, `gdbus` KWin positioning, `spectacle`, or reading the external title binary.
  - Always exit cleanly with `pengvin console quit` and delete temporary full-desktop screenshots (`*_full.png`).

### Session Discipline & Verification Guardrails
- **One Milestone Per Session:** Never run unbounded `/goal` across multiple milestones or the entire `TRACKER.md`. Stop for explicit user sign-off at each milestone boundary.
- **Hard Verification Gate (Zero False Pass Claims):** Any test run with `fail > 0`, required `skip > 0`, title/cutscene/loading-screen capture, or port menu collision is an automatic **FAIL**. Never mark `TRACKER.md` items `[x]` while live verification is still pending.
- **Snapshot & Restore User Config:** Automated harnesses must snapshot and restore `~/.local/share/PengVIn/mods/.pengvin/state.toml` in a `finally:` block so user mod preferences (e.g., `menu-mouse = false`) are never left altered.
- **1-Shot Proton Visual Pre-Flight:** On Windows/Proton ports (LMB), always verify bare port stability first (Gate 1), take 1 low-res pre-flight screenshot confirming true windowed `1280×720` on lower `DP-2` and real gameplay loaded before sending inputs, and abort after 1 boot/flashing/fullscreen anomaly instead of thrashing launches.
- **Disk & Quota Discipline:** Keep Cargo targets off the root NVMe (`/mnt/mp600/cargo-targets/...`), recycle/delete Codex scratch immediately rather than filling Trash, and pause Codex delegation to check with the user if either account drops below 25% 5h headroom.

## 5. Git & Catalog Hygiene
- Review the Pull request and the code that was just created for bugs — run a line-by-line `git diff` review before committing.
- Always commit in `~/Repos/viui` as `mraerozz <mraerozz@users.noreply.github.com>`.
- Keep `enabled = false` in the repository's `mod.toml` (only `enabled = true` in `~/.local/share/PengVIn/mods/viui/mod.toml`).
- Never include personal real names/emails or franchise names/acronyms in `mod.toml`, `README.md`, `TRACKER.md`, `AGENTS.md`, or source files.
