//! Build 1.0.2.1. Only accelerate a handoff while an actual replacement owns
//! the foreground. Never change the game clocks or the streaming state machine.
use super::{
    ALERT_ACTIVE, GAME_BASE, HANDLE_PAGE_ATTACH, HANDLE_PAGE_DETACH, HELP_CUSTOM_MODE,
    HELP_APP_HASH, HELP_PAGE_ACTIVE, MOD_ENABLED, MONOTONIC_EPOCH, PACK_HAS_HELP_HOOK,
    PACK_HAS_PHOTO_HOOK, PACK_HAS_SAVELOAD_HOOK, PAUSE_PAGE_ID, PAUSE_PAGE_PTR,
    PENGVIN_CUSTOM_MODE, PHOTO_APP_HASH, PHOTO_PAGE_ACTIVE, PauseNavTarget, REPLACE_ESC_MENU,
    SAVELOAD_APP_HASH, SAVELOAD_COVERED, SAVELOAD_CUSTOM_MODE, SAVELOAD_PAGE_ACTIVE, SETTINGS_CUSTOM_MODE,
    SETTINGS_PAGE_ID, SETTINGS_PAGE_PTR, SUBPAGE_COUNT, active_custom_menu_flags,
    install_checked_chain, monotonic_ms, photo_custom_active, read_u32, read_usize, rva_if_image,
};
use crate::host::{Host, LogLevel, title::Memory};
use std::cell::Cell;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

const HANDOFF_MS: u64 = 1200;
const CLOSE_HANDOFF_MS: u64 = 900;
const CLOSE_POST_DETACH_MS: u64 = 500;
const CURTAIN_MS: u64 = 1200;
const MAX_PINNED_STREAM_GROUPS: usize = 16;
const MIN_STREAM_GROUP_REQS: u16 = 1;
const MAX_STREAM_GROUP_REQS: u16 = 48;
// ABI verified 0x14402c880 / 0x14402c7b0: UIFlowStreamingGroup vtable RVA.
const VT_UIFLOW_STREAM_GROUP_RVA: usize = 0x658_f0c0;

#[derive(Clone, Copy, Debug)]
struct CurtainState {
    until_ms: u64,
    armed_gen: u64,
    pause_open: bool,
}

static UNTIL: AtomicU64 = AtomicU64::new(0);
static CLOSING_UNTIL: AtomicU64 = AtomicU64::new(0);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static CURTAIN: Mutex<Option<CurtainState>> = Mutex::new(None);
static SAFE: AtomicBool = AtomicBool::new(false);

static SKIPPED: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Default, serde::Serialize)]
struct Lifecycle {
    generation: u64,
    open_intent_ms: Option<u64>,
    attach_enter_ms: Option<u64>,
    attach_exit_ms: Option<u64>,
    first_safe_ms: Option<u64>,
    first_root_ms: Option<u64>,
    first_snapshot_ms: Option<u64>,
    first_overlay_ms: Option<u64>,
    first_overlay_lock_ms: Option<u64>,
    first_draw_ms: Option<u64>,
    first_render_ms: Option<u64>,
}

static LIFECYCLE: std::sync::LazyLock<Mutex<Lifecycle>> = std::sync::LazyLock::new(Default::default);
static CURTAIN_ARMS: AtomicU64 = AtomicU64::new(0);
static CURTAIN_SETTLES: AtomicU64 = AtomicU64::new(0);
static FADE_SEEN: AtomicU64 = AtomicU64::new(0);

impl Lifecycle {
    fn first_draw_to_render_ms(&self) -> Option<u64> {
        self.first_render_ms?.checked_sub(self.first_draw_ms?)
    }

    fn advance(&mut self, generation: u64, pause_attach: bool, now: u64) {
        // Only the next Pause attach may consume an unpaired physical intent.
        let intent = self.open_intent_ms.filter(|&t| {
            pause_attach && self.attach_enter_ms.is_none() && now.saturating_sub(t) <= HANDOFF_MS
        });
        *self = Self { generation, open_intent_ms: intent, ..Self::default() };
    }

    fn mark(&mut self, generation: u64, field: fn(&mut Self) -> &mut Option<u64>, now: u64) {
        if self.generation == generation {
            field(self).get_or_insert(now);
        }
    }
}

pub(crate) fn open_intent() {
    let mut life = LIFECYCLE.lock().unwrap_or_else(|e| e.into_inner());
    *life = Lifecycle {
        generation: generation(),
        open_intent_ms: Some(monotonic_ms()),
        ..Lifecycle::default()
    };
}

fn mark(gen_id: u64, field: fn(&mut Lifecycle) -> &mut Option<u64>) {
    if let Ok(mut life) = LIFECYCLE.lock() {
        life.mark(gen_id, field, monotonic_ms());
    }
}

pub(super) fn attach_exit(gen_id: u64) {
    mark(gen_id, |t| &mut t.attach_exit_ms);
}

pub(super) fn first_root(gen_id: u64) {
    mark(gen_id, |t| &mut t.first_root_ms);
}

pub(crate) fn first_snapshot(gen_id: u64) {
    mark(gen_id, |t| &mut t.first_snapshot_ms);
}

pub(crate) fn now_ms() -> u64 {
    monotonic_ms()
}

pub(crate) fn first_overlay_at(gen_id: u64, now_ms: u64) {
    if let Ok(mut life) = LIFECYCLE.lock() {
        life.mark(gen_id, |t| &mut t.first_overlay_ms, now_ms);
    }
}

pub(crate) fn first_overlay_lock(gen_id: u64) {
    mark(gen_id, |t| &mut t.first_overlay_lock_ms);
}

pub(crate) fn first_draw(gen_id: u64) {
    mark(gen_id, |t| &mut t.first_draw_ms);
}

pub(crate) fn first_render(gen_id: u64) {
    mark(gen_id, |t| &mut t.first_render_ms);
}

#[derive(Default)]
struct StreamGroups {
    pinned: Vec<usize>,
    // Clearing pins revokes future suppression, never an outstanding restore.
    // Only the destructor can invalidate a restore ticket (including address reuse).
    restoring: Vec<((usize, u64), u16)>,
    restore_failures: u64,
    suppressed: u64,
}

static GROUPS: std::sync::LazyLock<Mutex<StreamGroups>> = std::sync::LazyLock::new(Default::default);
static ENTER_SEEN: AtomicU64 = AtomicU64::new(0);
static ENTER_NOT_SAFE: AtomicU64 = AtomicU64::new(0);
static ENTER_NOT_OWNED: AtomicU64 = AtomicU64::new(0);
static ENTER_VTABLE: AtomicU64 = AtomicU64::new(0);
static ENTER_RANGE: AtomicU64 = AtomicU64::new(0);
static ENTER_FULL: AtomicU64 = AtomicU64::new(0);
static ENTER_DUPLICATE: AtomicU64 = AtomicU64::new(0);
static RELEASE_SEEN: AtomicU64 = AtomicU64::new(0);

impl StreamGroups {
    fn clear(&mut self) {
        self.pinned.clear();
    }

    fn destroyed(&mut self, item: usize) -> bool {
        self.restoring.retain(|&((ptr, _), _)| ptr != item);
        unpin_stream_group_from(&mut self.pinned, item)
    }

    fn suppress(
        &mut self,
        ticket: (usize, u64),
        safe: bool,
        owned: bool,
        count: u16,
        zero: impl FnOnce() -> bool,
    ) -> bool {
        if !safe || !owned || !self.pinned.contains(&ticket.0)
            || !(MIN_STREAM_GROUP_REQS..=MAX_STREAM_GROUP_REQS).contains(&count)
            || self.restoring.iter().any(|&((ptr, _), _)| ptr == ticket.0)
            || !zero()
        {
            return false;
        }
        self.restoring.push((ticket, count));
        self.suppressed += 1;
        true
    }

    fn restore(&mut self, ticket: (usize, u64), write: impl FnOnce(u16) -> bool) -> bool {
        let Some(i) = self.restoring.iter().position(|&(t, _)| t == ticket) else {
            return true; // Destructor ran while native code had control.
        };
        let (_, count) = self.restoring.swap_remove(i);
        let ok = write(count);
        if !ok {
            self.restore_failures += 1;
        }
        ok
    }
}

pub(crate) fn generation() -> u64 {
    GENERATION.load(Acquire)
}

pub(crate) fn cancel() {
    UNTIL.store(0, Release);
}

fn closing_active_at(
    now: u64,
    until: u64,
    mod_on: bool,
    replace_esc: bool,
    safe: bool,
    map: bool,
    alert: bool,
) -> bool {
    mod_on && replace_esc && safe && !map && !alert && until != 0 && now < until
}

pub(crate) fn closing_active() -> bool {
    let until = CLOSING_UNTIL.load(Acquire);
    if until == 0 {
        return false;
    }
    let now = monotonic_ms();
    if now >= until {
        let _ = CLOSING_UNTIL.compare_exchange(until, 0, Ordering::AcqRel, Acquire);
        return false;
    }
    closing_active_at(
        now,
        until,
        MOD_ENABLED.load(Acquire),
        REPLACE_ESC_MENU.load(Acquire),
        SAFE.load(Acquire),
        map_open(),
        ALERT_ACTIVE.load(Acquire),
    )
}

pub(crate) fn close_handoff() {
    if MOD_ENABLED.load(Acquire)
        && REPLACE_ESC_MENU.load(Acquire)
        && SAFE.load(Acquire)
        && !map_open()
        && !ALERT_ACTIVE.load(Acquire)
    {
        CLOSING_UNTIL.store(monotonic_ms() + CLOSE_HANDOFF_MS, Release);
    }
}

pub(crate) fn close_handoff_post_detach() {
    if MOD_ENABLED.load(Acquire)
        && REPLACE_ESC_MENU.load(Acquire)
        && SAFE.load(Acquire)
        && !map_open()
        && !ALERT_ACTIVE.load(Acquire)
    {
        CLOSING_UNTIL.store(monotonic_ms() + CLOSE_POST_DETACH_MS, Release);
    }
}

pub(crate) fn cancel_close() {
    CLOSING_UNTIL.store(0, Release);
}

fn advance_generation(attach: bool, id: Option<u64>) -> u64 {
    cancel();
    let mut life = LIFECYCLE.lock().unwrap_or_else(|e| e.into_inner());
    let next = GENERATION.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    let now = monotonic_ms();
    life.advance(next, id == Some(PAUSE_PAGE_ID), now);
    life.attach_enter_ms = attach.then_some(now);
    next
}

pub(super) fn page_changing() {
    advance_generation(false, None);
}

fn arm_curtain_mode(pause_open: bool) {
    if !MOD_ENABLED.load(Acquire) || !REPLACE_ESC_MENU.load(Acquire) || map_open() || ALERT_ACTIVE.load(Acquire) {
        return;
    }
    if let Ok(mut guard) = CURTAIN.lock() {
        CURTAIN_ARMS.fetch_add(1, Relaxed);
        *guard = Some(CurtainState {
            until_ms: monotonic_ms() + CURTAIN_MS,
            armed_gen: generation(),
            pause_open,
        });
    }
}

pub(crate) fn arm_curtain() {
    arm_curtain_mode(false);
}

pub(crate) fn arm_curtain_for_pause_open() {
    arm_curtain_mode(true);
}

pub(crate) fn clear_curtain() {
    if let Ok(mut guard) = CURTAIN.lock() {
        *guard = None;
    }
}

fn curtain_active_at(now: u64, until: u64, mod_on: bool, replace_esc: bool, map: bool, alert: bool) -> bool {
    mod_on && replace_esc && !map && !alert && until != 0 && now < until
}

pub(crate) fn curtain_active() -> bool {
    let mut guard = match CURTAIN.lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    let Some(state) = *guard else {
        return false;
    };
    let now = monotonic_ms();
    if now >= state.until_ms {
        *guard = None;
        return false;
    }
    curtain_active_at(
        now,
        state.until_ms,
        MOD_ENABLED.load(Acquire),
        REPLACE_ESC_MENU.load(Acquire),
        map_open(),
        ALERT_ACTIVE.load(Acquire),
    )
}

fn curtain_should_settle(state: CurtainState, current_gen: u64, pause_root_rendered: bool) -> bool {
    // Reject frames started before a newer transition armed the curtain.
    if current_gen < state.armed_gen {
        return false;
    }
    if state.pause_open {
        pause_root_rendered
    } else {
        current_gen > state.armed_gen
    }
}

pub(crate) fn settle_curtain(current_gen: u64, any_custom_rendered: bool, pause_root_rendered: bool) {
    if !any_custom_rendered {
        return;
    }
    if let Ok(mut guard) = CURTAIN.lock()
        && let Some(state) = *guard
        && curtain_should_settle(state, current_gen, pause_root_rendered)
    {
        CURTAIN_SETTLES.fetch_add(1, Relaxed);
        *guard = None;
    }
}

fn is_acceleratable_sf_movie(hash: u32) -> bool {
    !matches!(
        hash,
        crate::layout::HASH_HUD | crate::layout::HASH_MINIMAP
    )
}

fn stream_pinning_ready() -> bool {
    MOD_ENABLED.load(Acquire)
        && REPLACE_ESC_MENU.load(Acquire)
        && !map_open()
        && !ALERT_ACTIVE.load(Acquire)
        && UIFLOW_TRANS.handle.load(Acquire) != 0
        && STREAM_RELEASE.handle.load(Acquire) != 0
        && STREAM_DTOR.handle.load(Acquire) != 0
}

fn in_custom_menu_scope() -> bool {
    PAUSE_PAGE_PTR.load(Acquire) != 0
        || SETTINGS_PAGE_PTR.load(Acquire) != 0
        || HELP_PAGE_ACTIVE.load(Acquire)
        || SAVELOAD_PAGE_ACTIVE.load(Acquire)
        || PHOTO_PAGE_ACTIVE.load(Acquire)
}

pub(crate) fn map_open() -> bool {
    MAP.load(Acquire) != 0
}

pub(crate) fn clear_pinned_stream_groups() {
    if let Ok(mut groups) = GROUPS.lock() {
        groups.clear();
    }
}

fn pin_stream_group_into(groups: &mut Vec<usize>, item: usize, req_count: u16) -> bool {
    if item < 0x10000
        || !(MIN_STREAM_GROUP_REQS..=MAX_STREAM_GROUP_REQS).contains(&req_count)
        || groups.contains(&item)
        || groups.len() >= MAX_PINNED_STREAM_GROUPS
    {
        return false;
    }
    groups.push(item);
    true
}

fn unpin_stream_group_from(groups: &mut Vec<usize>, item: usize) -> bool {
    if let Some(pos) = groups.iter().position(|&p| p == item) {
        groups.swap_remove(pos);
        true
    } else {
        false
    }
}

// A Map attach can precede Pause bookkeeping or race a page-list snapshot.
pub(super) const MAP_PAGE_ID: u64 = 0x9273_ee38_8646_b488;
static MAP: AtomicUsize = AtomicUsize::new(0);

pub(super) fn attaching(page: usize, id: Option<u64>) -> u64 {
    cancel_close();
    let next = advance_generation(true, id);
    if id == Some(MAP_PAGE_ID) {
        MAP.store(page, Release);
        clear_curtain();
    }
    next
}

pub(super) fn detaching(page: usize) {
    page_changing();
    let _ = MAP.compare_exchange(page, 0, Ordering::AcqRel, Acquire);
}

pub(crate) fn uncovered_pause() -> bool {
    PAUSE_PAGE_PTR.load(Acquire) != 0 && SUBPAGE_COUNT.load(Acquire) == 0 && MAP.load(Acquire) == 0
}

pub(super) fn navigate(target: Option<PauseNavTarget>, game: Option<&str>) {
    use PauseNavTarget::*;
    let custom = match target {
        Some(Settings) => SETTINGS_CUSTOM_MODE.load(Acquire),
        Some(Pengvin) => PENGVIN_CUSTOM_MODE.load(Acquire),
        Some(Help) => PACK_HAS_HELP_HOOK.load(Acquire) || HELP_CUSTOM_MODE.load(Acquire),
        Some(PhotoStudio) => PACK_HAS_PHOTO_HOOK.load(Acquire) || photo_custom_active(),
        Some(Game) => REPLACE_ESC_MENU.load(Acquire),
        Some(SaveGame | LoadGame) => PACK_HAS_SAVELOAD_HOOK.load(Acquire) || SAVELOAD_CUSTOM_MODE.load(Acquire),
        None if matches!(game, Some("save" | "load")) => {
            PACK_HAS_SAVELOAD_HOOK.load(Acquire) || SAVELOAD_CUSTOM_MODE.load(Acquire)
        }
        _ => false,
    };
    if custom {
        arm_curtain();
        handoff();
    } else {
        clear_curtain();
        cancel();
    }
}

pub(super) fn menu_page(id: u64) -> bool {
    matches!(id, PAUSE_PAGE_ID | SETTINGS_PAGE_ID)
        || matches!(id as u32, HELP_APP_HASH | SAVELOAD_APP_HASH | PHOTO_APP_HASH)
}

fn owned() -> bool {
    if !MOD_ENABLED.load(Acquire)
        || SKIPPED.load(Relaxed) == hooks().len()
        || ALERT_ACTIVE.load(Acquire)
        || MAP.load(Acquire) != 0
        || HANDLE_PAGE_ATTACH.load(Acquire) == 0
        || HANDLE_PAGE_DETACH.load(Acquire) == 0
    {
        return false;
    }
    if SAVELOAD_PAGE_ACTIVE.load(Acquire) && SAVELOAD_COVERED.load(Acquire) {
        return false;
    }
    if curtain_active() {
        return true;
    }
    let (pause, game, settings, help, save) = active_custom_menu_flags();
    let pause_opening = REPLACE_ESC_MENU.load(Acquire)
        && PAUSE_PAGE_PTR.load(Acquire) != 0
        && SUBPAGE_COUNT.load(Acquire) == 0;
    // Never let an underlying Game drawer or Pause page confer ownership
    // on Map, a stock submenu or a modal above it.
    match SUBPAGE_COUNT.load(Acquire) {
        0 => {
            pause
                || pause_opening
                || (game
                    && SETTINGS_PAGE_PTR.load(Acquire) == 0
                    && !HELP_PAGE_ACTIVE.load(Acquire)
                    && !PHOTO_PAGE_ACTIVE.load(Acquire)
                    && !SAVELOAD_PAGE_ACTIVE.load(Acquire))
        }
        1 => settings || help || save || photo_custom_active(),
        // Save/Load can attach above another page. Its own coverage flag rules out
        // a native confirmation above it regardless of stack depth.
        _ => save,
    }
}

pub(crate) fn handoff() {
    if owned() {
        UNTIL.store(monotonic_ms() + HANDOFF_MS, Release);
    } else {
        cancel();
    }
}

// ABI verified 0x143ccdff0: no arguments, initial loading flag in result cell 0.
const H_INITIAL_LOADING: u64 = 0x24BA_3073_F323_F757;
// ABI verified 0x143cce040: no arguments, loading flag in result cell 0.
const H_LOADING: u64 = 0x6F9A_64F3_8E2B_40A7;
// ABI verified 0x144bf56c0: no arguments, cutscene flag in result cell 0.
const H_CUTSCENE: u64 = 0x5729_0336_25ED_A6F2;

/// Script tick only. No native calls from detours or under the manager lock.
/// `SAFE` tracks gameplay readiness (independent of `owned()`) so ESC and submenu
/// handoffs accelerate from frame 0 while menu stream groups stay warm across close/open.
pub(crate) fn refresh(host: &Host, ready: bool) {
    let gen_id = generation();
    let natives = host.natives();
    let gameplay_safe = ready
        && natives.on_script_thread()
        && [H_INITIAL_LOADING, H_LOADING, H_CUTSCENE]
            .into_iter()
            .all(|hash| {
                let mut out = [0u64; 1];
                // ABI verified 0x143ccdff0 / 0x143cce040 / 0x144bf56c0: () -> bool in result[0].
                unsafe { natives.invoke(hash, &[], &mut out) && out[0] == 0 }
            });
    SAFE.store(gameplay_safe, Release);
    if gameplay_safe {
        if owned() {
            mark(gen_id, |t| &mut t.first_safe_ms);
        }
    } else {
        clear_pinned_stream_groups();
        cancel();
        cancel_close();
    }
}

#[derive(Clone, Copy)]
struct Timing(bool);

impl Timing {
    fn window(now: u64, until: u64, safe: bool, custom: bool, map: bool) -> Self {
        Self(custom && safe && !map && now < until)
    }

    fn manager(self, dt: f32) -> f32 {
        if self.0 { 0.50 } else { dt }
    }

    fn animation(self, scale: f32, dt: f32, mult: f32) -> (f32, f32) {
        if self.0 && scale.is_finite() {
            anim_args(scale, mult)
        } else {
            (scale, dt)
        }
    }

    fn track(self, vt: usize, seconds: f32) -> f32 {
        if self.0 {
            duration(vt, seconds)
        } else {
            seconds
        }
    }

    fn ui(self, ms: u32, color: u32) -> (u32, u32) {
        if self.0 {
            (1, color & 0x00ff_ffff)
        } else {
            (ms, color)
        }
    }

    fn screen_or_flow(self, ms: u32) -> u32 {
        if self.0 { 0 } else { ms }
    }

    fn stamp(self, start: u32) -> u32 {
        if self.0 { backdate(start) } else { start }
    }
}

fn timing() -> Timing {
    let now = monotonic_ms();
    if closing_active() {
        return Timing::window(now, now + 1, SAFE.load(Acquire), true, MAP.load(Acquire) != 0);
    }
    let until = UNTIL.load(Acquire);
    if until == 0 {
        return Timing(false);
    }
    if now >= until {
        let _ = UNTIL.compare_exchange(until, 0, Ordering::AcqRel, Acquire);
        return Timing(false);
    }
    Timing::window(
        now,
        until,
        SAFE.load(Acquire),
        owned(),
        MAP.load(Acquire) != 0,
    )
}

struct Hook {
    name: &'static str,
    rva: usize,
    bytes: &'static [u8],
    original: AtomicUsize,
    handle: AtomicU64,
    calls: AtomicU64,
}

impl Hook {
    const fn new(name: &'static str, rva: usize, bytes: &'static [u8]) -> Self {
        Self {
            name,
            rva,
            bytes,
            original: AtomicUsize::new(0),
            handle: AtomicU64::new(0),
            calls: AtomicU64::new(0),
        }
    }

    fn count(&self) {
        self.calls.fetch_add(1, Relaxed);
    }
}

// ABI verified 0x14526acf0: manager, XMM1 dt, R8B, R9B, pointer and u32 on stack.
static MANAGER: Hook = Hook::new(
    "manager",
    0x526acf0,
    &[0x56, 0x57, 0x48, 0x81, 0xec, 0x88, 0, 0, 0],
);
// ABI verified 0x140591bf0: animation, XMM1 scale, XMM2 override delta.
static ANIMATION: Hook = Hook::new(
    "animation",
    0x591bf0,
    &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
);
// ABI verified 0x140591f20: track -> seconds in XMM0.
static TRACK: Hook = Hook::new(
    "track",
    0x591f20,
    &[0x48, 0x83, 0xec, 0x38, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x20],
);
// ABI verified 0x1422fd7b0: manager, ms, color, flags, fade direction.
static UI: Hook = Hook::new(
    "ui_fade",
    0x22fd7b0,
    &[0x56, 0x57, 0x8a, 0x44, 0x24, 0x38, 0x8b, 0x31],
);
// ABI verified 0x143238bb0: ms, direction, color pointer, flags, channel, mode.
static SCREEN: Hook = Hook::new(
    "screen_fade",
    0x3238bb0,
    &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55],
);
// ABI verified 0x1422c9370: object (+0x458 start stamp), XMM1 dt.
static FADE: Hook = Hook::new("fade300", 0x22c9370, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x68]);
// ABI verified 0x1427e8260: XMM0 seconds, EDX id -> EAX ms.
static FLOW: Hook = Hook::new(
    "flow_fade",
    0x27e8260,
    &[0x48, 0x83, 0xec, 0x38, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x20],
);
// ABI verified 0x14530d870: Win64 RCX wrapper, XMM1 dt; [wrapper+0xcc]&0x50 paused/rebuild, tail-calls 0x140590c90.
static SCALEFORM: Hook = Hook::new("sf_advance", 0x530d870, &[0x56, 0x48, 0x83, 0xec, 0x30]);
// ABI verified 0x141969770: Win64 RCX node, XMM1 dt, R8B force; [node+0x58]=u32 state (1->2 enter done), [node+0x40]=item.
static UIFLOW_TRANS: Hook = Hook::new(
    "uiflow_trans",
    0x1969770,
    &[0x56, 0x57, 0x48, 0x83, 0xec, 0x38],
);
// ABI verified 0x14402c880 -> 0x140a69620: Win64 RCX UIFlowStreamingGroup; [rcx+0x28]=u16 req_count, [rcx+0x20]=req_array -> u8 (AL=1 when released/idle).
static STREAM_RELEASE: Hook = Hook::new(
    "stream_release",
    0x402c880,
    &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
);
// ABI verified 0x14402c7b0: Win64 RCX UIFlowStreamingGroup, EDX deleting_flags.
static STREAM_DTOR: Hook = Hook::new(
    "stream_dtor",
    0x402c7b0,
    &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
);

fn hooks() -> [(&'static Hook, *const ()); 11] {
    [
        (&MANAGER, manager as *const ()),
        (&ANIMATION, animation as *const ()),
        (&TRACK, track as *const ()),
        (&UI, ui_fade as *const ()),
        (&SCREEN, screen_fade as *const ()),
        (&FADE, fade300 as *const ()),
        (&FLOW, flow_fade as *const ()),
        (&SCALEFORM, sf_advance as *const ()),
        (&UIFLOW_TRANS, uiflow_trans as *const ()),
        (&STREAM_RELEASE, stream_release as *const ()),
        (&STREAM_DTOR, stream_dtor as *const ()),
    ]
}

fn matches_prologue(expected: &[u8], live: &[u8]) -> bool {
    !expected.is_empty() && live == expected
}

pub(super) fn install(host: &Host) {
    let base = GAME_BASE.load(Acquire);
    if !super::check_title_build(host) || base == 0 {
        return;
    }
    SKIPPED.store(0, Relaxed);
    for (hook, detour) in hooks() {
        let target = base + hook.rva;
        // The chain API can match the original image even after a jump was
        // installed. Inspect live bytes first to avoid stacking accelerators.
        let mut bytes = vec![0; hook.bytes.len()];
        if host.memory().read(target, &mut bytes) && matches_prologue(hook.bytes, &bytes) {
            install_checked_chain(
                host,
                hook.name,
                target,
                detour as usize,
                &hook.original,
                &hook.handle,
                hook.bytes,
            );
        } else {
            host.log(
                LogLevel::Info,
                &format!(
                    "viui: skipping {} at {:#x} (prologue mismatch or existing hook)",
                    hook.name, hook.rva
                ),
            );
        }
        if hook.handle.load(Acquire) == 0 {
            SKIPPED.fetch_add(1, Relaxed);
        }
    }
}

pub(super) fn uninstall(host: &Host) {
    SAFE.store(false, Release);
    clear_curtain();
    cancel_close();
    clear_pinned_stream_groups();
    page_changing();
    let api = host.hooks();
    for (hook, _) in hooks() {
        let handle = hook.handle.swap(0, Ordering::AcqRel);
        if handle != 0 {
            // ABI verified 0x14526acf0 and peers: host v1.6 remove(ctx, live handle).
            api.remove(handle);
        }
    }
}

pub(crate) fn status() -> serde_json::Value {
    let mut counts = serde_json::Map::new();
    let mut total = 0u64;
    let mut installed = 0;
    for (hook, _) in hooks() {
        let calls = hook.calls.load(Relaxed);
        total = total.saturating_add(calls);
        installed += usize::from(hook.handle.load(Acquire) != 0);
        counts.insert(hook.name.into(), calls.into());
    }
    let (pinned_groups, suppressed, failures) = {
        let groups = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
        (groups.pinned.len(), groups.suppressed, groups.restore_failures)
    };
    let life = *LIFECYCLE.lock().unwrap_or_else(|e| e.into_inner());
    let mut payload = serde_json::json!({
        "first_draw_to_render_ms": life.first_draw_to_render_ms(),
        "safe": SAFE.load(Acquire),
        "owned": owned(),
        "handoff_remaining_ms": UNTIL.load(Acquire).saturating_sub(monotonic_ms()),
        "closing_active": closing_active(),
        "close_handoff_remaining_ms": CLOSING_UNTIL.load(Acquire).saturating_sub(monotonic_ms()),
        "curtain_arm_count": CURTAIN_ARMS.load(Relaxed),
        "curtain_settle_count": CURTAIN_SETTLES.load(Relaxed),
        "fade300_seen": FADE_SEEN.load(Relaxed),
        "fade300_accelerated": FADE.calls.load(Relaxed),
        "release_seen": RELEASE_SEEN.load(Relaxed),
        "release_suppressed": suppressed,
        "restore_failures": failures,
        "enter_seen": ENTER_SEEN.load(Relaxed),
        "enter_pinned": UIFLOW_TRANS.calls.load(Relaxed),
        "enter_rejected_not_safe": ENTER_NOT_SAFE.load(Relaxed),
        "enter_rejected_not_owned": ENTER_NOT_OWNED.load(Relaxed),
        "enter_rejected_vtable": ENTER_VTABLE.load(Relaxed),
        "enter_rejected_range": ENTER_RANGE.load(Relaxed),
        "enter_rejected_full": ENTER_FULL.load(Relaxed),
        "enter_rejected_duplicate": ENTER_DUPLICATE.load(Relaxed),
        "installed_hooks": installed,
        "skipped_hooks": SKIPPED.load(Relaxed),
        "active": timing().0,
        "curtain_active": curtain_active(),
        "pinned_stream_groups": pinned_groups,
        "accelerated_calls": total,
        "calls": counts,
    });
    if let serde_json::Value::Object(fields) = serde_json::json!(life) {
        payload.as_object_mut().unwrap().extend(fields);
    }
    payload
}

// ABI verified 0x140591f20: each vtable slot +0x08 resolves to GetDuration.
const TRACKS: [usize; 5] = [0x61a9110, 0x61a91f0, 0x61a9240, 0x61b01e0, 0x61b2600];

fn duration(vtable: usize, seconds: f32) -> f32 {
    // 0xa22d89 subtracts duration from cyclic carry. Zero would stall the loop.
    if seconds.is_finite() && seconds > 0.01 && TRACKS.contains(&vtable) {
        0.01
    } else {
        seconds
    }
}

fn anim_args(scale: f32, mult: f32) -> (f32, f32) {
    (
        1.0f32.copysign(scale),
        (0.16 / mult.abs().max(1.0)).clamp(0.02, 0.16),
    )
}

fn backdate(start: u32) -> u32 {
    if start == 0 {
        0
    } else {
        start.wrapping_sub(500)
    }
}

// ABI verified 0x14526acf0: Win64 manager, dt, two byte flags, pointer, u32.
extern "win64" fn manager(mgr: usize, dt: f32, a: u8, b: u8, data: usize, id: u32) {
    super::guard_detour(|| {
        let orig: extern "win64" fn(usize, f32, u8, u8, usize, u32) =
            unsafe { std::mem::transmute(MANAGER.original.load(Acquire)) };
        let new = timing().manager(dt);
        if new.to_bits() != dt.to_bits() {
            MANAGER.count();
        }
        orig(mgr, new, a, b, data, id);
    })
}

type Progress = (u32, usize);
fn progress(anim: usize) -> Option<Progress> {
    Some((read_u32(anim.checked_add(0x200)?)?, read_usize(anim)?))
}

thread_local! { static DRAINING: Cell<bool> = const { Cell::new(false) }; }

fn drain(
    initial: Progress,
    mut sample: impl FnMut() -> Option<Progress>,
    mut step: impl FnMut() -> bool,
) {
    const MAX_EXTRA: usize = 8;
    if DRAINING.replace(true) {
        return;
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            DRAINING.set(false);
        }
    }
    let _reset = Reset;
    let mut seen = [initial; MAX_EXTRA + 1];
    for i in 1..=MAX_EXTRA {
        let Some(next) = sample() else { break };
        if next.0 == 0 || next.1 == 0 || seen[..i].contains(&next) {
            break;
        }
        seen[i] = next;
        if !step() {
            break;
        }
    }
}

// ABI verified 0x140591bf0: Win64 RCX animation, XMM1 scale, XMM2 override dt.
extern "win64" fn animation(anim: usize, scale: f32, dt: f32) {
    super::guard_detour(|| animation_inner(anim, scale, dt))
}

fn animation_inner(anim: usize, scale: f32, dt: f32) {
    let orig: extern "win64" fn(usize, f32, f32) =
        unsafe { std::mem::transmute(ANIMATION.original.load(Acquire)) };
    let policy = timing();
    if !policy.0 || DRAINING.get() || !scale.is_finite() {
        return orig(anim, scale, dt);
    }
    let Some(mult) = anim
        .checked_add(0x23c)
        .and_then(read_u32)
        .map(f32::from_bits)
    else {
        return orig(anim, scale, dt);
    };
    let epoch = generation();
    let (scale, dt) = policy.animation(scale, dt, mult);
    let initial = progress(anim);
    ANIMATION.count();
    orig(anim, scale, dt);
    if let (Some(initial), Some(host)) = (initial, crate::session_host()) {
        drain(
            initial,
            || progress(anim),
            || {
                if epoch != generation() || !timing().0 {
                    return false;
                }
                // ABI verified 0x140591bf0: step the original with the same signed scale and override.
                let ok = host
                    .memory()
                    .run_guarded(|| orig(anim, scale, dt))
                    .is_ok();
                if ok {
                    ANIMATION.count();
                }
                ok
            },
        );
    }
}

// ABI verified 0x140591f20: Win64 RCX track -> XMM0 seconds.
extern "win64" fn track(ptr: usize) -> f32 {
    super::guard_detour(|| {
        let orig: extern "win64" fn(usize) -> f32 =
            unsafe { std::mem::transmute(TRACK.original.load(Acquire)) };
        let policy = timing();
        let seconds = orig(ptr);
        if policy.0
            && let Some(vt) = read_usize(ptr).and_then(rva_if_image)
        {
            let new = policy.track(vt, seconds);
            if new < seconds {
                TRACK.count();
            }
            return new;
        }
        seconds
    })
}

// ABI verified 0x1422fd7b0: Win64 RCX object, EDX ms, R8D ARGB, R9B flag, stack direction.
extern "win64" fn ui_fade(ptr: usize, ms: u32, color: u32, flag: u8, direction: u8) {
    super::guard_detour(|| {
        let orig: extern "win64" fn(usize, u32, u32, u8, u8) =
            unsafe { std::mem::transmute(UI.original.load(Acquire)) };
        let (new_ms, new_color) = timing().ui(ms, color);
        if (new_ms, new_color) != (ms, color) {
            UI.count();
        }
        orig(ptr, new_ms, new_color, flag, direction)
    })
}

// ABI verified 0x143238bb0: Win64 ECX ms, DL direction, R8 color, R9D flags, stack channel and mode.
extern "win64" fn screen_fade(
    ms: u32,
    direction: u8,
    color: usize,
    flags: u32,
    channel: u32,
    mode: u32,
) {
    super::guard_detour(|| {
        // ABI verified 0x143238bb0: ms, direction, color pointer, flags, channel, mode.
        let orig: extern "win64" fn(u32, u8, usize, u32, u32, u32) =
            unsafe { std::mem::transmute(SCREEN.original.load(Acquire)) };
        let new = timing().screen_or_flow(ms);
        if new != ms {
            SCREEN.count();
        }
        orig(new, direction, color, flags, channel, mode);
    })
}

// ABI verified 0x1422c9370: Win64 RCX object, XMM1 dt.
extern "win64" fn fade300(ptr: usize, dt: f32) {
    super::guard_detour(|| {
        FADE_SEEN.fetch_add(1, Relaxed);
        let orig: extern "win64" fn(usize, f32) =
            unsafe { std::mem::transmute(FADE.original.load(Acquire)) };
        let policy = timing();
        if policy.0 && let Some(host) = crate::session_host()
            && let Some(addr) = ptr.checked_add(0x458)
            && let Some(start) = read_u32(addr).filter(|&v| v != 0)
            // ABI verified 0x1422c93cc: elapsed uses the u32 stamp at +0x458, cleared at 0x1422c9438.
            && unsafe { host.memory().write(addr, &policy.stamp(start).to_le_bytes()) }
        {
            FADE.count();
        }
        orig(ptr, dt);
    })
}

// ABI verified 0x1427e8260: Win64 XMM0 seconds, EDX id -> EAX ms.
extern "win64" fn flow_fade(seconds: f32, id: u32) -> u32 {
    super::guard_detour(|| {
        let orig: extern "win64" fn(f32, u32) -> u32 =
            unsafe { std::mem::transmute(FLOW.original.load(Acquire)) };
        let ms = orig(seconds, id);
        let new = timing().screen_or_flow(ms);
        if new != ms {
            FLOW.count();
        }
        new
    })
}

thread_local! { static IN_SF_ADVANCE: Cell<bool> = const { Cell::new(false) }; }

// ABI verified 0x14530d870: Win64 RCX wrapper, XMM1 dt; [wrapper+0xcc]&0x50 paused/rebuild, tail-calls 0x140590c90.
// ABI verified 0x140590c90..0x140590cfc: [wrapper+0xc0]=GFx::Movie*, vtable+0xb0=GFx::Movie::Advance(movie, dt, catchup, 0).
extern "win64" fn sf_advance(wrapper: usize, dt: f32) {
    super::guard_detour(|| sf_advance_inner(wrapper, dt))
}

fn sf_advance_inner(wrapper: usize, dt: f32) {
    let orig: extern "win64" fn(usize, f32) =
        unsafe { std::mem::transmute(SCALEFORM.original.load(Acquire)) };
    if timing().0
        && dt > 0.0
        && dt.is_finite()
        && wrapper >= 0x10000
        && !IN_SF_ADVANCE.replace(true)
    {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                IN_SF_ADVANCE.set(false);
            }
        }
        let _reset = Reset;
        // Restrict acceleration away from HUD/Minimap Scaleform movies (wrapper+0xb0->*fe holds movie filename hash).
        let is_owned_menu_movie = wrapper
            .checked_add(0xb0)
            .and_then(read_usize)
            .filter(|&fe| fe >= 0x10000)
            .and_then(read_u32)
            .is_some_and(is_acceleratable_sf_movie);
        if is_owned_menu_movie
            && let Some(host) = crate::session_host()
            && let Some(flags_dword) = wrapper.checked_add(0xcc).and_then(read_u32)
            && (flags_dword as u8) & 0x50 == 0
            && let Some(movie) = wrapper.checked_add(0xc0).and_then(read_usize)
            && movie >= 0x10000
            && let Some(vtable) = read_usize(movie)
            && vtable >= 0x10000
            && let Some(adv_addr) = vtable.checked_add(0xb0).and_then(read_usize)
            && adv_addr >= 0x10000
        {
            // ABI verified 0x140590cfc: GFx::Movie::Advance(RCX=movie, XMM1=dt, R8D=catchup, R9B=0).
            let adv_fn: unsafe extern "win64" fn(usize, f32, u32, u8) =
                unsafe { std::mem::transmute(adv_addr) };
            let ok = host
                .memory()
                .run_guarded(|| unsafe { adv_fn(movie, 1.0_f32, 6u32, 0u8) })
                .is_ok();
            if ok {
                SCALEFORM.count();
            }
        }
    }
    orig(wrapper, dt);
}

// ABI verified 0x141969770: Win64 RCX node, XMM1 dt, R8B force; [node+0x58]=u32 state (1->2 enter done), [node+0x40]=item.
extern "win64" fn uiflow_trans(node: usize, dt: f32, force: u8) {
    super::guard_detour(|| uiflow_trans_inner(node, dt, force))
}

fn uiflow_trans_inner(node: usize, dt: f32, force: u8) {
    let orig: extern "win64" fn(usize, f32, u8) =
        unsafe { std::mem::transmute(UIFLOW_TRANS.original.load(Acquire)) };
    let before_state = if node >= 0x10000 {
        node.checked_add(0x58).and_then(read_u32)
    } else {
        None
    };
    orig(node, dt, force);
    if before_state != Some(1) {
        return;
    }
    let after_state = node.checked_add(0x58).and_then(read_u32);
    if after_state != Some(2) {
        return;
    }
    // Lifetime count of all 1 -> 2 transitions, including non-streaming items and
    // transitions before the first safe menu tick. Compare rejection counter deltas
    // for the same interval. Never retroactively pin a pre-ownership entry.
    ENTER_SEEN.fetch_add(1, Relaxed);
    if !SAFE.load(Acquire) {
        ENTER_NOT_SAFE.fetch_add(1, Relaxed);
        return;
    }
    let mut state = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    let groups = &mut state.pinned;
    let rejected = if !SAFE.load(Acquire) {
        &ENTER_NOT_SAFE
    } else if !stream_pinning_ready() || !in_custom_menu_scope() || !owned() {
        &ENTER_NOT_OWNED
    } else if let Some(item) = node.checked_add(0x40).and_then(read_usize)
        // ABI verified 0x1969770/0x17f8590: node+0x40 points to the group with vtable at +0.
        && item >= 0x10000
        && read_usize(item).and_then(rva_if_image) == Some(VT_UIFLOW_STREAM_GROUP_RVA)
    {
        // ABI verified 0x402c880: u16 request count at group+0x28.
        let count = item.checked_add(0x28).and_then(read_u32).unwrap_or(0) as u16;
        if !(MIN_STREAM_GROUP_REQS..=MAX_STREAM_GROUP_REQS).contains(&count) {
            &ENTER_RANGE
        } else if groups.contains(&item) {
            &ENTER_DUPLICATE
        } else if pin_stream_group_into(groups, item, count) {
            UIFLOW_TRANS.count();
            return;
        } else {
            &ENTER_FULL
        }
    } else {
        &ENTER_VTABLE
    };
    rejected.fetch_add(1, Relaxed);
}

// ABI verified 0x14402c880 -> 0x140a69620: Win64 RCX UIFlowStreamingGroup; [rcx+0x28]=u16 req_count, [rcx+0x20]=req_array -> u8 (AL=1 when released/idle).
extern "win64" fn stream_release(item: usize) -> u8 {
    super::guard_detour(|| stream_release_inner(item))
}

fn stream_release_inner(item: usize) -> u8 {
    let orig: extern "win64" fn(usize) -> u8 =
        unsafe { std::mem::transmute(STREAM_RELEASE.original.load(Acquire)) };
    let ticket = (item, RELEASE_SEEN.fetch_add(1, Relaxed));
    if item >= 0x10000 && SAFE.load(Acquire) && let Some(host) = crate::session_host()
        && let Ok(mut groups) = GROUPS.lock()
        && groups.pinned.contains(&item)
        // ABI verified 0x17f8590/0x402c880: group vtable at +0, request count is low u16 at +0x28.
        && read_usize(item).and_then(rva_if_image) == Some(VT_UIFLOW_STREAM_GROUP_RVA)
        && let Some(addr) = item.checked_add(0x28)
        && let Some(count) = read_u32(addr).map(|v| v as u16)
        && groups.suppress(
            ticket,
            SAFE.load(Acquire),
            stream_pinning_ready(),
            count,
            || unsafe { host.memory().write(addr, &0u16.to_le_bytes()) },
        )
    {
        drop(groups); // Native release can re-enter the destructor.
        STREAM_RELEASE.count();
        let done = orig(item);
        let mut groups = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
        let restored = groups.restore(ticket, |original| {
            // ABI verified 0x17f8590/0x402c880: restore only the live group's u16 count.
            read_usize(item).and_then(rva_if_image) == Some(VT_UIFLOW_STREAM_GROUP_RVA)
                && unsafe { host.memory().write(addr, &original.to_le_bytes()) }
        });
        drop(groups);
        if !restored {
            host.log(LogLevel::Warn, "viui: streaming group request count restore failed");
        }
        return done;
    }
    orig(item)
}

// ABI verified 0x14402c7b0: Win64 RCX UIFlowStreamingGroup, EDX deleting_flags.
extern "win64" fn stream_dtor(item: usize, flags: u32) -> usize {
    super::guard_detour(|| {
        let orig: extern "win64" fn(usize, u32) -> usize =
            unsafe { std::mem::transmute(STREAM_DTOR.original.load(Acquire)) };
        if item >= 0x10000
            && let Ok(mut groups) = GROUPS.lock()
            && groups.destroyed(item)
        {
            STREAM_DTOR.count();
        }
        orig(item, flags)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlowReadinessMode {
    NativeEvent(u32),
    UncoveredPauseOnly,
}

// pengvin_menu/menu.rs:50-53,1740-1768 routes PengVIn through Settings
// and opens Exit directly. Dispatch still needs the original event.
fn flow_readiness_mode(event: u32) -> FlowReadinessMode {
    match event {
        0x5045_4E47 => FlowReadinessMode::NativeEvent(0x0FD0_408D),
        0x4558_4954 => FlowReadinessMode::UncoveredPauseOnly,
        ev => FlowReadinessMode::NativeEvent(ev),
    }
}

/// Follow TriggerFlowAction's read-only lookups. A row can already have an
/// accept component while its flow is still entering or lacks the event.
/// Leave mutation and final validation to the engine.
pub(super) fn flow_ready(mem: Memory, ctx: usize, event: u32) -> bool {
    fn lookup(mem: Memory, ctx: usize, event: u32) -> Option<()> {
        let base = GAME_BASE.load(Acquire);
        if base == 0 {
            return None;
        }
        // ABI verified 0x14230bbe0 / 0x14402d560: *context is the registry key.
        let registry = read_usize(base + 0x999abe0)?;
        let key = read_u32(ctx)?;
        let buckets = read_usize(registry.checked_add(0x348)?)?;
        let count = read_u32(registry.checked_add(0x350)?)?;
        if count == 0 || buckets < 0x10000 {
            return None;
        }
        // ABI verified 0x140504440: (buckets, u32 count, u32 key) -> flow pointer or null.
        let flow =
            unsafe { mem.call_win64(base + 0x504440, &[buckets as u64, count.into(), key.into()]) }
                .ok()? as usize;
        // ABI verified 0x145de07f0 / 0x14088b410: require root, prefer top of stack.
        let root = read_usize(flow.checked_add(0x30)?)?;
        if root < 0x10000 {
            return None;
        }
        let depth = read_u32(flow + 0x18)? as u16;
        let owner = if depth == 0 {
            root
        } else {
            read_usize(read_usize(flow + 0x10)?.checked_add((depth as usize - 1) * 8)?)?
        };
        // ABI verified 0x1440430f0 / 0x14402e8a0: pending activity requires an interruptible transition.
        let count = read_u32(owner.checked_add(0xfc)?)?;
        let stack = read_usize(owner.checked_add(0x100)?)?;
        // ABI verified 0x14045e690 / 0x14045e6d0: last record stride 0xc0, entries +0x10/+0x18.
        let last = stack.checked_add(count.checked_sub(1)? as usize * 0xc0)?;
        let transition = read_usize(last.checked_add(0x18)?)?;
        let busy = read_usize(last + 0x10)? != 0
            || read_usize(owner.checked_add(0x108)?)? != 0
            || (transition != 0 && read_u32(transition.checked_add(0xac)?)? == 2);
        // ABI verified 0x145de08c0: transition +0xa9 permits interruption.
        if busy && (transition == 0 || read_u32(transition.checked_add(0xa9)?)? as u8 == 0) {
            return None;
        }
        // ABI verified 0x1404a5760: last state pointer from +0xd8 array, u16 count at +0xe0.
        let depth = read_u32(owner + 0xe0)? as u16;
        let state =
            read_usize(read_usize(owner + 0xd8)?.checked_add(depth.checked_sub(1)? as usize * 8)?)?;
        let count = read_u32(state.checked_add(0x30)?)?;
        let table = read_usize(state.checked_add(0x38)?)?;
        if count == 0 || table < 0x10000 {
            return None;
        }
        // ABI verified 0x14402ec60: (u32 bucket count, table, u32 event) -> action or null.
        let action = unsafe {
            mem.call_win64(
                base + 0x402ec60,
                &[count.into(), table as u64, event.into()],
            )
        }
        .ok()?;
        (action != 0).then_some(())
    }
    let before = generation();
    if !uncovered_pause() {
        return false;
    }
    match flow_readiness_mode(event) {
        FlowReadinessMode::UncoveredPauseOnly => true,
        FlowReadinessMode::NativeEvent(ev) => lookup(mem, ctx, ev).is_some() && before == generation(),
    }
}

/// A deadline also identifies the restoration generation. A late scene
/// completion must not clear a newer request from the script thread.
pub(super) struct Restore(AtomicU64);

impl Restore {
    pub(super) const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    fn now() -> u64 {
        MONOTONIC_EPOCH
            .get_or_init(Instant::now)
            .elapsed()
            .as_nanos() as u64
    }

    pub(super) fn request(&self) {
        let until = Self::now() + 2_000_000_000;
        self.0.fetch_max(until, Ordering::AcqRel);
    }

    pub(super) fn pending(&self) -> Option<u64> {
        let token = self.0.load(Acquire);
        if token == 0 {
            return None;
        }
        if Self::now() >= token {
            self.acknowledge(token);
            return None;
        }
        Some(token)
    }

    pub(super) fn acknowledge(&self, token: u64) {
        let _ = self.0.compare_exchange(token, 0, Ordering::AcqRel, Acquire);
    }

    pub(super) fn clear(&self) {
        self.0.store(0, Release);
    }
}

#[cfg(test)]
pub(super) fn expire_curtain() {
    CURTAIN.lock().unwrap().as_mut().unwrap().until_ms = monotonic_ms();
}

#[cfg(test)]
pub(super) fn with_closing_window(run: impl FnOnce(fn())) {
    let safe = SAFE.swap(true, Ordering::AcqRel);
    close_handoff();
    run(|| CLOSING_UNTIL.store(monotonic_ms(), Release));
    SAFE.store(safe, Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_to_render_requires_both_marks_in_order() {
        let mut life = Lifecycle::default();
        assert_eq!(life.first_draw_to_render_ms(), None);
        life.first_draw_ms = Some(36116);
        assert_eq!(life.first_draw_to_render_ms(), None);
        life.first_render_ms = Some(36269);
        assert_eq!(life.first_draw_to_render_ms(), Some(153));
        life.first_draw_ms = Some(36269);
        assert_eq!(life.first_draw_to_render_ms(), Some(0));
        life.first_draw_ms = Some(36270);
        assert_eq!(life.first_draw_to_render_ms(), None);
        life.first_draw_ms = None;
        assert_eq!(life.first_draw_to_render_ms(), None);
    }

    #[test]
    fn readiness_follows_intercepted_and_native_events() {
        use FlowReadinessMode::*;
        assert_eq!(flow_readiness_mode(0x5045_4E47), NativeEvent(0x0FD0_408D));
        assert_eq!(flow_readiness_mode(0x4558_4954), UncoveredPauseOnly);
        assert_eq!(flow_readiness_mode(0x0FD0_408D), NativeEvent(0x0FD0_408D));
    }

    #[test]
    fn track_floor_is_positive_and_vtable_scoped() {
        for vt in TRACKS {
            for seconds in [0.010001, 0.1, 1.0, f32::MAX] {
                assert_eq!(duration(vt, seconds), 0.01);
            }
            for seconds in [-1.0, 0.0, 0.002, 0.01, f32::INFINITY, f32::NAN] {
                assert_eq!(duration(vt, seconds).to_bits(), seconds.to_bits());
            }
            assert_eq!(duration(vt + 8, 0.65), 0.65);
        }
    }

    #[test]
    fn animation_preserves_sign_and_bounds_delta() {
        assert_eq!(anim_args(-3.0, -2.0), (-1.0, 0.08));
        assert_eq!(anim_args(0.0, 0.0), (1.0, 0.16));
        assert_eq!(anim_args(-0.0, 0.25), (-1.0, 0.16));
        assert_eq!(anim_args(3.0, 100.0), (1.0, 0.02));
    }

    #[test]
    fn root_to_render_markers_separate_overlay_wait_and_drawing_by_generation() {
        let mut life = Lifecycle::default();
        life.advance(5, true, 10);
        life.mark(5, |t| &mut t.first_root_ms, 13);
        life.mark(5, |t| &mut t.first_overlay_ms, 14);
        life.mark(5, |t| &mut t.first_snapshot_ms, 15);
        life.mark(5, |t| &mut t.first_overlay_lock_ms, 16);
        life.mark(5, |t| &mut t.first_draw_ms, 17);
        life.mark(5, |t| &mut t.first_render_ms, 18);
        life.mark(5, |t| &mut t.first_root_ms, 20);
        assert_eq!(life.first_render_ms.unwrap() - life.first_root_ms.unwrap(), 5);
        assert_eq!(life.first_overlay_lock_ms.unwrap() - life.first_overlay_ms.unwrap(), 2);
        life.advance(6, false, 21);
        life.mark(5, |t| &mut t.first_render_ms, 22);
        assert!([life.first_root_ms, life.first_snapshot_ms, life.first_overlay_ms,
            life.first_overlay_lock_ms, life.first_draw_ms, life.first_render_ms]
            .iter().all(Option::is_none));
    }

    #[test]
    fn fade_backdates_only_nonzero_stamps_with_wrap() {
        assert_eq!(backdate(0), 0);
        assert_eq!(backdate(800), 300);
        assert_eq!(backdate(42), 42u32.wrapping_sub(500));
    }

    #[test]
    fn drain_rejects_recursion_stalls_and_cycles_and_caps_at_eight() {
        let steps = |states: &[usize]| {
            let mut it = states.iter();
            let mut n = 0;
            drain(
                (1, 1),
                || it.next().map(|&ptr| (1, ptr)),
                || {
                    drain(
                        (1, 1),
                        || panic!("recursive sample"),
                        || panic!("recursive update"),
                    );
                    n += 1;
                    true
                },
            );
            assert!(!DRAINING.get());
            n
        };
        assert_eq!(steps(&[1, 2]), 0);
        assert_eq!(steps(&[2, 2, 3]), 1);
        assert_eq!(steps(&[2, 3, 2, 4]), 2);
        assert_eq!(steps(&[2, 3, 4, 5, 6, 7, 8, 9, 10]), 8);
        drain((1, 1), || Some((0, 2)), || panic!("finished animation"));
    }

    #[test]
    fn stock_unowned_map_unsafe_and_expired_pass_through_all_seven() {
        for policy in [
            Timing::window(0, HANDOFF_MS, true, false, false),
            Timing::window(0, HANDOFF_MS, true, true, true),
            Timing::window(0, HANDOFF_MS, false, true, false),
            Timing::window(HANDOFF_MS, HANDOFF_MS, true, true, false),
            Timing::window(0, 0, true, true, false),
        ] {
            assert_eq!(policy.manager(0.016), 0.016);
            assert_eq!(policy.animation(-0.5, 0.1, 3.0), (-0.5, 0.1));
            assert_eq!(policy.track(TRACKS[0], 0.2), 0.2);
            assert_eq!(policy.ui(90, 0xffabcdef), (90, 0xffabcdef));
            assert_eq!(policy.screen_or_flow(400), 400);
            assert_eq!(policy.stamp(900), 900);
            assert_eq!(policy.screen_or_flow(150), 150);
        }
        let policy = Timing::window(1199, HANDOFF_MS, true, true, false);
        assert_eq!(policy.manager(0.016), 0.50);
        assert_eq!(policy.ui(0, 0xffabcdef), (1, 0xabcdef));
        assert_eq!(policy.screen_or_flow(90), 0);
        assert_eq!(policy.stamp(900), 400);
    }

    #[test]
    fn existing_jumps_truncation_and_build_mismatches_skip_detours() {
        for (hook, _) in hooks() {
            let bytes = hook.bytes;
            assert!(matches_prologue(bytes, bytes));
            assert!(!matches_prologue(bytes, &bytes[1..]));
            let mut other = bytes.to_vec();
            other[0] = 0xe9;
            assert!(!matches_prologue(bytes, &other));
            other.copy_from_slice(bytes);
            *other.last_mut().unwrap() ^= 1;
            assert!(!matches_prologue(bytes, &other));
        }
    }

    #[test]
    fn scene_acknowledgement_cannot_consume_a_newer_request() {
        let restore = Restore::new();
        restore.request();
        let token = restore.pending().unwrap();
        restore.acknowledge(token - 1);
        assert_eq!(restore.pending(), Some(token));
        restore.acknowledge(token);
        assert_eq!(restore.pending(), None);
    }

    #[test]
    fn curtain_respects_flags_map_alert_and_expiry() {
        assert!(curtain_active_at(500, 1200, true, true, false, false));
        assert!(!curtain_active_at(1200, 1200, true, true, false, false));
        assert!(!curtain_active_at(500, 0, true, true, false, false));
        assert!(!curtain_active_at(500, 1200, false, true, false, false));
        assert!(!curtain_active_at(500, 1200, true, false, false, false));
        assert!(!curtain_active_at(500, 1200, true, true, true, false));
        assert!(!curtain_active_at(500, 1200, true, true, false, true));
        // Stale frame from gen 4 must not clear a curtain armed at gen 5.
        let sub_swap = CurtainState {
            until_ms: 1200,
            armed_gen: 5,
            pause_open: false,
        };
        assert!(!curtain_should_settle(sub_swap, 4, true));
        assert!(!curtain_should_settle(sub_swap, 5, true));
        assert!(curtain_should_settle(sub_swap, 6, false));
        let root_return = CurtainState {
            until_ms: 1200,
            armed_gen: 5,
            pause_open: true,
        };
        assert!(!curtain_should_settle(root_return, 4, true));
        assert!(!curtain_should_settle(root_return, 5, false));
        assert!(curtain_should_settle(root_return, 5, true));
    }

    #[test]
    fn closing_handoff_respects_flags_and_expiry() {
        assert!(closing_active_at(500, 900, true, true, true, false, false));
        assert!(!closing_active_at(900, 900, true, true, true, false, false));
        assert!(!closing_active_at(500, 0, true, true, true, false, false));
        assert!(!closing_active_at(500, 900, false, true, true, false, false));
        assert!(!closing_active_at(500, 900, true, false, true, false, false));
        assert!(!closing_active_at(500, 900, true, true, false, false, false));
        assert!(!closing_active_at(500, 900, true, true, true, true, false));
        assert!(!closing_active_at(500, 900, true, true, true, false, true));
        cancel_close();
        assert!(!closing_active());
    }

    #[test]
    fn menu_page_tracks_application_variants_but_excludes_map() {
        for id in [
            PAUSE_PAGE_ID, SETTINGS_PAGE_ID, super::super::PHOTO_PAGE_ID,
            0x5b0f_413e_ba9b_b6f6, 0xab22_72fa_ba9b_b6f6,
            0xab22_72fa_0000_0000 | u64::from(SAVELOAD_APP_HASH),
            0xab22_72fa_0000_0000 | u64::from(PHOTO_APP_HASH),
        ] {
            assert!(menu_page(id), "{id:x}");
        }
        for id in [MAP_PAGE_ID, 0, 0xab22_72fa_dead_beef] {
            assert!(!menu_page(id), "{id:x}");
        }
    }

    #[test]
    fn opening_times_keep_only_first_observations_in_their_generation() {
        let mut t = Lifecycle { open_intent_ms: Some(11), ..Default::default() };
        t.advance(1, true, 12);
        t.mark(1, |t| &mut t.attach_enter_ms, 12);
        t.mark(1, |t| &mut t.attach_exit_ms, 21);
        t.mark(1, |t| &mut t.first_safe_ms, 23);
        t.mark(1, |t| &mut t.first_root_ms, 25);
        t.mark(1, |t| &mut t.first_render_ms, 26);
        t.mark(1, |t| &mut t.first_render_ms, 27);
        assert_eq!(t.open_intent_ms, Some(11));
        assert_eq!(t.first_render_ms, Some(26));
        t.advance(2, true, 30);
        t.mark(1, |t| &mut t.attach_exit_ms, 31);
        t.mark(1, |t| &mut t.first_render_ms, 32);
        assert_eq!(t.generation, 2);
        assert!([t.open_intent_ms, t.attach_enter_ms, t.attach_exit_ms, t.first_root_ms,
            t.first_safe_ms, t.first_render_ms].iter().all(Option::is_none));
        t.open_intent_ms = Some(33);
        t.advance(3, false, 34);
        assert_eq!(t.open_intent_ms, None);
    }

    #[test]
    fn stream_release_rechecks_safety_scope_count_and_write_before_suppression() {
        let mut groups = StreamGroups::default();
        let item = 0x20000;
        groups.pinned.push(item);
        for (safe, owned, count) in [(false, true, 1), (true, false, 1), (true, true, 0), (true, true, 49)] {
            assert!(!groups.suppress((item, 1), safe, owned, count, || panic!("unexpected write")));
        }
        assert!(!groups.suppress((item, 1), true, true, 1, || false));
        assert_eq!(groups.suppressed, 0);
        let mut count = 48;
        assert!(groups.suppress((item, 2), true, true, count, || { count = 0; true }));
        groups.clear();
        assert_eq!(count, 0);
        assert!(groups.restore((item, 2), |original| { count = original; true }));
        assert_eq!(count, 48);
        assert!(!groups.suppress((item, 3), true, true, count, || panic!("cleared pin")));
        assert_eq!((groups.suppressed, groups.restore_failures), (1, 0));
    }

    #[test]
    fn stream_release_disarms_destroyed_tickets_and_counts_failed_restores() {
        let mut groups = StreamGroups::default();
        let item = 0x20000;
        groups.pinned.push(item);
        assert!(groups.suppress((item, 1), true, true, 1, || true));
        assert!(groups.destroyed(item));
        groups.pinned.push(item);
        assert!(groups.suppress((item, 2), true, true, 1, || true));
        assert!(groups.restore((item, 1), |_| panic!("stale write after address reuse")));
        assert!(!groups.restore((item, 2), |_| false));
        assert_eq!((groups.suppressed, groups.restore_failures), (2, 1));
        assert!(groups.restoring.is_empty());
    }

    #[test]
    fn stream_group_pin_enforces_bounds_dedup_and_dtor_removal() {
        let mut groups = Vec::new();
        assert!(!pin_stream_group_into(&mut groups, 0x1000, 4));
        assert!(!pin_stream_group_into(&mut groups, 0x20000, 0));
        assert!(!pin_stream_group_into(&mut groups, 0x20000, 49));
        for i in 0..MAX_PINNED_STREAM_GROUPS {
            assert!(pin_stream_group_into(&mut groups, 0x20000 + i * 0x100, 12));
        }
        assert!(!pin_stream_group_into(&mut groups, 0x20000, 12));
        assert!(!pin_stream_group_into(&mut groups, 0x30000, 12));
        assert_eq!(groups.len(), MAX_PINNED_STREAM_GROUPS);
        assert!(unpin_stream_group_from(&mut groups, 0x20200));
        assert!(!unpin_stream_group_from(&mut groups, 0x20200));
        assert!(pin_stream_group_into(&mut groups, 0x30000, 48));
        assert_eq!(groups.len(), MAX_PINNED_STREAM_GROUPS);
    }

    #[test]
    fn stream_release_preserves_native_completion_return_value() {
        let mut groups = StreamGroups::default();
        let ticket = (0x20000, 7);
        groups.pinned.push(ticket.0);
        let mut count = 3u16;
        assert!(groups.suppress(ticket, true, true, count, || {
            count = 0;
            true
        }));
        let done = {
            assert_eq!(count, 0);
            1u8 // Simulated AL=1 completion from 0x14402c880 -> 0x140a69620
        };
        assert!(groups.restore(ticket, |orig| {
            count = orig;
            true
        }));
        assert_eq!((done, count), (1, 3));
    }
}
