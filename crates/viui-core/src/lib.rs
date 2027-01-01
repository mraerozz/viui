//! VIUI portable runtime.
//!
//! Ships v0.2:
//! - Core `VIUI` host runtime + `viui-sdk` cross-mod event bus (`viui:*` topics)
//! - Folder-based shareable theme & HUD layout packs with automatic file-watcher hot-reload
//! - ABI v1.6 chained detours on `Scaleform::MovieImpl::SetViewport`, `fwuiObjectBase::UpdateColor`,
//!   `fwuiPage::OnAttachToTree` / `OnDetachFromTree`, and localized text lookup cache
//! - Live in-game HUD Layout & Theme Editor (`Shift+F8`)
//! - Independent Modular HUD Widgets (Vitals, Money, Weapon/Ammo)
//! - PC Pause Dashboard overlay (docks on ESC Pause with quick modules, themes, and HUD toggles)
//! - PC Radio Interface (`F10`, mouse-friendly grid, persistent pinned favorites, scroll & volume)
//! - PC Weapon Wheel / Hotbar (`Tab` / `Shift+F10`, click, scroll-wheel cycling, and `0–9` slot equip)
//! - Interactive Vehicle Control Panel (`Shift+F9`)

#![recursion_limit = "256"]

pub mod host;
#[cfg(test)]
mod test_support;
mod audio_spectrum;
mod custom_alert;
mod custom_help;
mod custom_pengvin;
mod custom_photo;
mod custom_saveload;
mod custom_settings;
mod editor;
mod fwui_hooks;
mod help_markup;
mod hud_widgets;
mod input;
mod keypad_input;
mod keypad_trace;
mod layout;
mod luau_runtime;
mod pause_dashboard;
mod photo_slider;
mod radio_library;
mod radio_logos;
mod radio_panel;
mod render;
mod settings_sidebar;
mod state;
mod svg_atlas;
mod theme;
mod ui_kit;
mod vehicle_menu;
mod vehicle_panel;
mod weapon_panel;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::host::config::{ActionId, ConfigId, KeyChord};
use crate::host::events::{EVENT_EXCLUDE_SELF, EventFn, Events, Subscription};
use crate::host::input::{
    BLOCK_KEYBOARD, MOD_ALT, MOD_CTRL, MOD_SHIFT, VK_SHIFT, VK_RSHIFT, PAD_B, Pad, VK_0, VK_9, VK_BACK, VK_DELETE, VK_DOWN, VK_E, VK_ESCAPE, VK_F, VK_F8, VK_F9, VK_F10,
    VK_LEFT, VK_LSHIFT, VK_Q, VK_R, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use crate::host::draw::Overlay;
use crate::host::{Host, LogLevel};
pub use crate::host::HostBackend;
pub use viui_sdk::MAX_EVENT_PAYLOAD_BYTES;
use viui_sdk::{
    FocusChangedEvent, TOPIC_FOCUS_CHANGED,
    InputMode, PackDirRegistration, PanelActionEvent, PanelSpec, PluginRegistration,
    TOPIC_PANEL_ACTION, TOPIC_READY, TOPIC_REGISTER_PACK_DIR, TOPIC_REGISTER_PANEL,
    TOPIC_REGISTER_PLUGIN, TOPIC_THEME_CHANGED, TOPIC_STATE_QUERY, TOPIC_STATE_REPLY,
    TOPIC_STATE_CHANGED, TOPIC_UNREGISTER_PANEL, STATE_SCHEMA_VERSION,
    StateQueryRequest, StateReplyEvent, StateChangedEvent, ViuiStateSnapshot, UnregisterPanelRequest,
};

use custom_alert::{AlertUiAction, CustomAlertModal};
use custom_help::{CustomHelpMenu, HelpUiAction};
use custom_pengvin::CustomPengvinMenu;
use custom_photo::{CustomPhotoMenu, PhotoUiAction};
use custom_saveload::{CustomSaveLoadMenu, SaveLoadUiAction};
use custom_settings::{
    CustomSettingsMenu, SettingsMutation, MutationQueue, RevertStep, TextRequest,
    snapshot_settings_vm_with_labels,
};
use editor::{EditorTab, HudThemeEditor};
use fwui_hooks::transitions;
use fwui_hooks::{VehicleDispatch, VehicleTrace};
use fwui_hooks::{
    AlertHandle, AlertModalSnapshot, HookBridge, PauseActivitySnapshot, PauseDrawerObservation, PauseNavTarget, PauseRowInfo, PauseRowKind,
    PhotoTelemetrySnapshot, PromptsBarSnapshot, QuickSelectSnapshot, QuickSelectTab, SaveLoadSnapshot,
};
use hud_widgets::{HudDisplayMode, ModularHud};
use input::InputRouter;
use luau_runtime::{FrameTiming, LuauAction, LuauRuntime, MenuKeys, MinimapViewContext, PauseViewContext};
use pause_dashboard::PauseDashboard;
use photo_slider::{PhotoSliderDrive, PhotoSliderGoal, PhotoSliderTick};
use radio_panel::RadioPanel;
use render::{CustomFontCache, Rect, draw_button, draw_panel_shell};
use settings_sidebar::SettingsSidebar;
use state::{GameStateProvider, RadioCommand, VehicleCommand, WeaponCommand};
use theme::PackManager;
use vehicle_menu::{QuickSelectOwner, VehicleMenuRenderer, VehicleMenuSnapshot};
use vehicle_panel::VehicleControlPanel;
use weapon_panel::{QuickSelectAction, WeaponPanel, WeaponStyle};

// ABI verified 0x04BD5E70: group i32, action hash u32, f32 bits in three u64 cells -> BOOL.
const H_SET_CONTROL_VALUE_NEXT_FRAME: u64 = 0x045C_4FA1_175D_A798;

// Only generation tokens cross callback boundaries. Upgrade the weak reference
// under the lock and release it before calling any reentrant host service.
static LIVE_INSTANCE: Mutex<std::sync::Weak<ViuiMod>> = Mutex::new(std::sync::Weak::new());
static INIT_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static NEXT_SESSION: AtomicUsize = AtomicUsize::new(1);

struct InitGuard;

impl InitGuard {
    fn acquire() -> Result<Self, String> {
        if INIT_IN_PROGRESS
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("viui initialization already in progress".into());
        }
        let active = LIVE_INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        if active.strong_count() != 0 {
            INIT_IN_PROGRESS.store(false, Ordering::Release);
            return Err("viui already registered".into());
        }
        Ok(Self)
    }
}

impl Drop for InitGuard {
    fn drop(&mut self) {
        INIT_IN_PROGRESS.store(false, Ordering::Release);
    }
}

fn live_instance() -> Option<Arc<ViuiMod>> {
    LIVE_INSTANCE.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
}

fn session_host() -> Option<Host> {
    live_instance().map(|m| m.host.clone())
}

const MAX_STATE_QUERIES: usize = 64;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct FocusState {
    cursor_captured: bool,
    owner: Option<&'static str>,
}

impl FocusState {
    fn from_mode(mode: InputMode, surface: Option<&'static str>) -> Self {
        let cursor_captured = mode != InputMode::HudPassive;
        Self {
            cursor_captured,
            owner: surface.or(cursor_captured.then_some("panel")),
        }
    }

    fn payload(self) -> String {
        viui_sdk::event_payload(&FocusChangedEvent {
            schema: STATE_SCHEMA_VERSION,
            cursor_captured: self.cursor_captured,
            focus_owner: self.owner.map(str::to_owned),
        }).expect("focus owner is a bounded surface name")
    }
}

fn warn_throttled(host: &Host, last: &Mutex<Option<Instant>>, message: &str) {
    let mut previous = last.lock().unwrap_or_else(|e| e.into_inner());
    if previous.is_some_and(|time| time.elapsed() < Duration::from_secs(5)) {
        return;
    }
    *previous = Some(Instant::now());
    drop(previous);
    host.log(LogLevel::Warn, message);
}

#[derive(Default)]
struct PluginHostState {
    plugins: Vec<PluginRegistration>,
    panels: Vec<PanelSpec>,
    keep_cursor_visible: bool,
    queries: Vec<StateQueryRequest>,
    last_focus: Option<FocusState>,
    previous: Option<Arc<ViuiStateSnapshot>>,
    revision: u64,
}

struct StateBatch {
    focus: Option<FocusState>,
    state: Arc<ViuiStateSnapshot>,
    revision: u64,
    changed: Vec<String>,
    queries: Vec<StateQueryRequest>,
}

impl StateBatch {
    /// Returns true if any state event exceeded the wire limit.
    fn publish(self, mut emit: impl FnMut(&str, &str)) -> bool {
        let mut dropped = false;
        let focus = self.focus.map(FocusState::payload);
        if self.queries.is_empty() && let Some(payload) = &focus {
            emit(TOPIC_FOCUS_CHANGED, payload);
        }
        if !self.changed.is_empty() {
            let event = StateChangedEvent {
                schema: STATE_SCHEMA_VERSION,
                revision: self.revision,
                changed: self.changed,
            };
            if let Some(payload) = viui_sdk::event_payload(&event) {
                emit(TOPIC_STATE_CHANGED, &payload);
            } else {
                dropped = true;
            }
        }
        for request in self.queries {
            if let Some(payload) = &focus {
                emit(TOPIC_FOCUS_CHANGED, payload);
            }
            let event = StateReplyEvent {
                schema: STATE_SCHEMA_VERSION,
                client_id: request.client_id,
                request_id: request.request_id,
                revision: self.revision,
                state: (*self.state).clone(),
            };
            if let Some(payload) = viui_sdk::event_payload(&event) {
                emit(TOPIC_STATE_REPLY, &payload);
            } else {
                dropped = true;
            }
        }
        dropped
    }
}

impl PluginHostState {
    fn enqueue_query(&mut self, query: StateQueryRequest) -> bool {
        if self.queries.len() >= MAX_STATE_QUERIES {
            return false;
        }
        self.queries.push(query);
        true
    }

    fn collect_events(&mut self, state: ViuiStateSnapshot, focus: FocusState) -> StateBatch {
        // Each query gets a focus snapshot even when the owner has not changed.
        let publish_focus = self.last_focus.replace(focus) != Some(focus) || !self.queries.is_empty();
        let mut changed = Vec::new();
        if let Some(old) = &self.previous {
            for (key, differs) in [
                ("enabled", old.enabled != state.enabled),
                ("theme", old.theme != state.theme),
                ("hud", old.hud != state.hud),
                ("layout", old.layout != state.layout),
            ] {
                if differs {
                    changed.push(key.to_owned());
                }
            }
        }
        if !changed.is_empty() {
            self.revision += 1;
        }
        let state = Arc::new(state);
        self.previous = Some(Arc::clone(&state));
        StateBatch {
            focus: publish_focus.then_some(focus),
            state,
            revision: self.revision,
            changed,
            queries: std::mem::take(&mut self.queries),
        }
    }

    /// Returns whether the input router needs to reconsider this panel.
    fn upsert_panel(&mut self, spec: PanelSpec) -> bool {
        if let Some(existing) = self.panels.iter_mut()
            .find(|p| p.plugin_id == spec.plugin_id && p.panel_id == spec.panel_id)
        {
            let changed = existing.visible != spec.visible || existing.input_mode != spec.input_mode;
            *existing = spec;
            changed
        } else {
            let visible = spec.visible;
            self.panels.push(spec);
            visible
        }
    }

    fn unregister(&mut self, request: &UnregisterPanelRequest) -> bool {
        let before = self.panels.len();
        self.panels
            .retain(|p| p.plugin_id != request.plugin_id || p.panel_id != request.panel_id);
        before != self.panels.len()
    }

    fn input_mode(&self, mut mode: InputMode) -> InputMode {
        for panel in &self.panels {
            if !panel.visible {
                continue;
            }
            mode = match (mode, panel.input_mode) {
                (InputMode::ModalCursor, _) | (_, InputMode::ModalCursor) => InputMode::ModalCursor,
                (InputMode::HoldWheel, _) | (_, InputMode::HoldWheel) => InputMode::HoldWheel,
                _ => InputMode::HudPassive,
            };
        }
        mode
    }
}

/// A deadline bounds failure recovery. Successful actions never wait for it.
struct Request<T> {
    generation: u64,
    deadline: Instant,
    action: T,
}

impl<T> Request<T> {
    fn new(generation: u64, action: T) -> Self {
        Self {
            generation,
            deadline: Instant::now() + Duration::from_millis(1200),
            action,
        }
    }

    fn menu(action: T) -> Self {
        Self::new(transitions::generation(), action)
    }

    fn current(&self, generation: u64) -> bool {
        self.generation == generation && Instant::now() < self.deadline
    }
}

const CAROUSEL_STEP_BUSY_TICKS: u8 = 45;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CarouselIdentity {
    id: usize,
    node_ptr: usize,
    widget_hash: u32,
    texture_key: u64,
}

impl CarouselIdentity {
    fn capture(menu: &VehicleMenuSnapshot, id: usize) -> Option<Self> {
        let cell = menu.cells.get(id.checked_sub(1)?)?;
        (cell.id == id).then_some(Self {
            id,
            node_ptr: cell.node_ptr,
            widget_hash: cell.widget_hash,
            texture_key: cell.texture_key,
        })
    }
}

// Presence of a walk means Navigate has already mutated native state. From this
// point on only the publication indices and the live controller identify it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CarouselWalk {
    target_pub_idx: i32,
    last_pub_idx: i32,
    list_ptr: usize,
    view_ptr: usize,
    fc_ptr: usize,
    fc_is_primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingVehicle {
    generation: u64,
    tab: vehicle_menu::VehicleMenuTab,
    action: vehicle_menu::MenuAction,
    item: Option<CarouselIdentity>,
    station: Option<u32>,
    walk: Option<CarouselWalk>,
    direction: i8,
    steps_remaining: u8,
    busy_ticks_left: u8,
}

impl PendingVehicle {
    fn new(menu: &VehicleMenuSnapshot, action: vehicle_menu::MenuAction) -> Option<Self> {
        if !menu.allows(action) { return None; }
        let (item, station) = match action {
            vehicle_menu::MenuAction::Select(id, known) => {
                let bound = menu.carousel_hash.filter(|_| menu.centered_cell == Some(id));
                (Some(CarouselIdentity::capture(menu, id)?), known.or(bound))
            }
            _ => (None, None),
        };
        Some(Self {
            generation: menu.generation, tab: menu.tab, action, item, station, walk: None,
            direction: 0, steps_remaining: 0, busy_ticks_left: CAROUSEL_STEP_BUSY_TICKS,
        })
    }

    fn prepare(&mut self, menu: &VehicleMenuSnapshot, trace: &mut VehicleTrace) -> Option<VehicleDispatch> {
        use VehicleDispatch::*;
        if menu.page_hash != vehicle_menu::MAIN_PAGE || menu.tab != self.tab {
            trace.reason = "page_or_tab_changed";
            return Some(Rejected);
        }
        if self.walk.is_some() { return None; }
        if self.generation != menu.generation || !menu.allows(self.action) {
            trace.reason = "stale_action";
            return Some(Rejected);
        }
        if let vehicle_menu::MenuAction::Select(id, _) = self.action {
            if CarouselIdentity::capture(menu, id) != self.item
                || (menu.centered_cell == Some(id)
                    && self.station.zip(menu.carousel_hash).is_some_and(|(known, live)| known != live))
            {
                trace.reason = "recycled_item";
                return Some(Rejected);
            }
            let Some(delta) = HookBridge::carousel_click_delta(&menu.cells, id, menu.centered_cell) else {
                trace.reason = "no_center";
                return Some(Busy);
            };
            let Ok(steps) = u8::try_from(delta.unsigned_abs()) else {
                trace.reason = "invalid_distance";
                return Some(Rejected);
            };
            self.direction = delta.signum() as i8;
            self.steps_remaining = steps;
        }
        None
    }
}

#[derive(Default)]
struct VehicleInput {
    pending: Option<PendingVehicle>,
    seq: u64,
    trace: std::collections::VecDeque<serde_json::Value>,
}

impl VehicleInput {
    fn record(&mut self, click: PendingVehicle, outcome: &str, detail: VehicleTrace) {
        self.seq = self.seq.wrapping_add(1);
        let mut row = serde_json::json!(detail);
        row["seq"] = self.seq.into();
        row["action"] = format!("{:?}", click.action).into();
        row["tab"] = click.tab.name().into();
        row["generation"] = click.generation.into();
        row["outcome"] = outcome.into();
        if self.trace.len() == 16 { self.trace.pop_front(); }
        self.trace.push_back(row);
    }

    fn cancel(&mut self, reason: &'static str) {
        if let Some(click) = self.pending.take() {
            let mut trace = VehicleTrace::default();
            trace.reason = reason;
            self.record(click, "Rejected", trace);
        }
    }

    fn capture(&mut self, menu: &VehicleMenuSnapshot, action: vehicle_menu::MenuAction, source: &'static str) {
        if let Some(click) = PendingVehicle::new(menu, action) {
            self.cancel("superseded");
            let mut trace = VehicleTrace::default();
            trace.reason = source;
            self.record(click, "Captured", trace);
            self.pending = Some(click);
        }
    }

    fn dispatch_vehicle_action(
        &mut self,
        menu: &VehicleMenuSnapshot,
        radio: &state::RadioSnapshot,
        dispatch: impl FnOnce(&PendingVehicle, &mut VehicleTrace) -> VehicleDispatch,
    ) -> Option<RadioCommand> {
        use VehicleDispatch::*;
        let mut click = self.pending.take()?;
        let mut trace = VehicleTrace::default();
        let result = click.prepare(menu, &mut trace).unwrap_or_else(|| dispatch(&click, &mut trace));
        let outcome = match result {
            Busy if click.busy_ticks_left == 0 => {
                trace.reason = "busy_timeout";
                "Rejected"
            }
            Busy => {
                click.busy_ticks_left -= 1;
                self.pending = Some(click);
                "Busy"
            }
            Stepped { target_pub_idx, observed_pub_idx, list_ptr, view_ptr, fc_ptr, fc_is_primary } => {
                click.walk = Some(CarouselWalk {
                    target_pub_idx, last_pub_idx: observed_pub_idx, list_ptr, view_ptr, fc_ptr, fc_is_primary,
                });
                click.steps_remaining -= 1;
                click.busy_ticks_left = CAROUSEL_STEP_BUSY_TICKS;
                self.pending = Some(click);
                "Stepped"
            }
            ReachedTarget => "ReachedTarget",
            Submitted => "Submitted",
            Rejected => "Rejected",
        };
        self.record(click, outcome, trace);
        if matches!(result, Submitted | ReachedTarget)
            && let vehicle_menu::MenuAction::Select(_, Some(hash)) = click.action
        {
            // The original handle may have rotated out of view. Validate the explicit
            // station against the new center once the logical walk has completed.
            if click.walk.is_some() && let Some(center) = menu.centered_cell {
                click.action = vehicle_menu::MenuAction::Select(center, Some(hash));
            }
            return menu.selection_station(click.action, radio)
                .map(|hash| RadioCommand::TuneStation { index: None, hash });
        }
        None
    }
}

const DRAWER_TIMEOUT: Duration = Duration::from_millis(600);

#[derive(Default, Debug, PartialEq, Eq)]
enum DrawerPending {
    #[default]
    None,
    Entry(Instant),
    Cancel(Instant),
    Uncertain(Instant),
    TimedOut,
}

#[derive(Default)]
struct PauseDrawer {
    pending: DrawerPending,
    pad_b_down: bool,
    rejected_resume: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
struct DrawerDecision {
    owned: bool,
    yielding: bool,
}

impl PauseDrawer {
    fn switch_mode(&mut self, dashboard: &PauseDashboard, luau: &mut LuauRuntime, input: &mut InputRouter) -> bool {
        self.pending = DrawerPending::None;
        self.rejected_resume = None;
        luau.game_capture_zone = None;
        input.set_passive_capture_zone(None);
        dashboard.enabled && dashboard.replace_stock
    }

    fn finish_resume(&mut self, generation: u64, rc: u32) -> bool {
        // TriggerFlowAction returns 1 only when the downstream flow accepts the event.
        self.rejected_resume = (rc != 1).then_some(generation);
        rc == 1
    }

    fn pad_cancel_edge(&mut self, buttons: u32) -> bool {
        let down = buttons & PAD_B != 0;
        let edge = down && !self.pad_b_down;
        self.pad_b_down = down;
        edge
    }

    fn cancel(&mut self, now: Instant) {
        self.pending = DrawerPending::Cancel(now + DRAWER_TIMEOUT);
    }

    fn reconcile(&mut self, observation: PauseDrawerObservation, owned: bool, now: Instant) -> DrawerDecision {
        use PauseDrawerObservation::*;
        if self.rejected_resume == Some(transitions::generation()) && observation != Detached {
            return DrawerDecision { owned: false, yielding: true };
        }
        self.rejected_resume = None;
        let (owned, yielding) = match observation {
            Root | Covered if matches!(self.pending, DrawerPending::Entry(until) if now < until) => {
                return DrawerDecision { owned: false, yielding: true };
            }
            Detached | Root => (false, false),
            Covered => (owned, true),
            Game => {
                if matches!(self.pending, DrawerPending::Cancel(until) if now < until) {
                    return DrawerDecision { owned: true, yielding: true };
                }
                (true, false)
            }
            Unknown => {
                // Yield immediately. Repeated ambiguous frames never renew the deadline.
                let until = match self.pending {
                    DrawerPending::Entry(t) | DrawerPending::Cancel(t) | DrawerPending::Uncertain(t) => t,
                    DrawerPending::None => now + DRAWER_TIMEOUT,
                    DrawerPending::TimedOut => now,
                };
                if now >= until {
                    self.pending = DrawerPending::TimedOut;
                } else if self.pending == DrawerPending::None {
                    self.pending = DrawerPending::Uncertain(until);
                }
                return DrawerDecision { owned: owned && now < until, yielding: true };
            }
        };
        self.pending = DrawerPending::None;
        DrawerDecision { owned, yielding }
    }
}

fn pad_back_edge(held: &AtomicUsize, slot: u32, connected: bool, buttons: u32) -> bool {
    let Some(mask) = 1usize.checked_shl(slot) else { return false };
    if connected && buttons & PAD_B != 0 {
        held.fetch_or(mask, Ordering::Relaxed) & mask == 0
    } else {
        held.fetch_and(!mask, Ordering::Relaxed);
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyOwner {
    Pause, Game, Settings, Pengvin, Help, SaveLoad, Alert, Photo, Radio,
}

#[derive(Default)]
struct PendingKeys {
    owner: Option<KeyOwner>,
    keys: MenuKeys,
}

impl PendingKeys {
    fn for_menu(&self, owner: KeyOwner) -> MenuKeys {
        if self.owner == Some(owner) { self.keys } else { MenuKeys::default() }
    }

    fn record(&mut self, owner: KeyOwner, vk: u8, down: bool, repeats: u16) {
        if !down || repeats != 0 { return; }
        if self.owner != Some(owner) {
            self.owner = Some(owner);
            self.keys = MenuKeys::default();
        }
        match vk {
            VK_UP => self.keys.up = true,
            VK_DOWN => self.keys.down = true,
            VK_LEFT => self.keys.left = true,
            VK_RIGHT => self.keys.right = true,
            VK_RETURN => self.keys.enter = true,
            VK_ESCAPE => self.keys.back = true,
            VK_Q => self.keys.tab_prev = true,
            VK_E => self.keys.tab_next = true,
            VK_DELETE => self.keys.delete = true,
            VK_R => self.keys.r = true,
            VK_F8 => self.keys.f8 = true,
            _ => {}
        }
    }
}

fn drawer_cancel_key(vk: u8, down: bool, repeats: u16) -> bool {
    down && repeats == 0 && matches!(vk, VK_ESCAPE | VK_BACK)
}

enum PauseAction {
    Resume,
    Navigate(PauseNavTarget),
    Row { row: PauseRowInfo, from_game: bool },
    Enter(PauseRowInfo),
}

// Only clear stale gameplay panels on entry. The dashboard can open these same
// panels deliberately once the root has rendered.
fn prepare_pause_root(
    entering: bool, radio: &mut RadioPanel, vehicle: &mut VehicleControlPanel, weapons: &mut WeaponPanel,
) {
    if entering {
        radio.close();
        vehicle.close();
        weapons.close();
    }
}

fn game_target_compatible(game: bool, action: Option<&PauseAction>, drawer: &DrawerPending) -> bool {
    if matches!(drawer, DrawerPending::Cancel(_)) {
        return false;
    }
    match action {
        Some(PauseAction::Enter(_) | PauseAction::Navigate(PauseNavTarget::Game)) => true,
        None => game || matches!(drawer, DrawerPending::Entry(_)),
        _ => false,
    }
}

fn pause_yielding_focus(pending: &Option<Request<PauseAction>>) -> bool {
    matches!(pending, Some(Request { action: PauseAction::Enter(_), .. }))
}

fn same_row(old: &PauseRowInfo, live: &PauseRowInfo) -> bool {
    old.id == live.id
        && old.grid_id == live.grid_id
        && old.kind == live.kind
        && old.grid_ptr == live.grid_ptr
        && old.item_ptr == live.item_ptr
        && old.event_hash == live.event_hash
        && old.flow_ctx == live.flow_ctx
        && old.accept_script_channel == live.accept_script_channel
        && old.accept_script_msg == live.accept_script_msg
        && live.actionable()
}

fn wheel_changed(old: &QuickSelectSnapshot, new: &QuickSelectSnapshot) -> bool {
    old.open != new.open || old.tab != new.tab || old.scene != new.scene
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingWheelActivate {
    target: fwui_hooks::QuickSelectTarget,
    frames_left: u8,
}

fn tick_pending_wheel_activate(
    pending: &mut Option<PendingWheelActivate>,
    qs: &QuickSelectSnapshot,
) -> Option<fwui_hooks::QuickSelectTarget> {
    let request = pending.as_mut()?;
    let target = request.target;
    // target() includes the tab, scene, card, texture and cycle identity.
    if !qs.open || request.frames_left == 0 || qs.target(target.index) != Some(target) {
        *pending = None;
        return None;
    }
    if qs.selected_slot == Some(target.index) {
        *pending = None;
        return qs.slots[target.index].can_accept.then_some(target);
    }
    request.frames_left -= 1;
    None
}

struct WheelActivation {
    target: fwui_hooks::QuickSelectTarget,
}

impl Request<WheelActivation> {
    fn confirmed(&self, generation: u64, wheel: &QuickSelectSnapshot) -> bool {
        self.current(generation) && wheel.selection() == Some(self.action.target)
    }
}

// Console-only hold diagnostics. Explicit edges bypass the single-tap release queue.
fn diagnostic_hold(name: &str) -> Option<(u8, bool)> {
    if let Some((key, edge @ ("down" | "up"))) = name.rsplit_once('_')
        && let Some(vk) = keypad_input::diagnostic_vk(key)
    {
        return Some((vk, edge == "down"));
    }
    let vk = match name {
        "tab_down" | "tab_up" => VK_TAB,
        "w_down" | "w_up" => 0x57,
        "a_down" | "a_up" => 0x41,
        "s_down" | "s_up" => 0x53,
        "d_down" | "d_up" => 0x44,
        "f_down" | "f_up" => VK_F,
        "x_down" | "x_up" => 0x58,
        "esc_down" | "esc_up" => VK_ESCAPE,
        "enter_down" | "enter_up" => VK_RETURN,
        "e_down" | "e_up" => VK_E,
        "up_down" | "up_up" => VK_UP,
        "down_down" | "down_up" => VK_DOWN,
        "left_down" | "left_up" => VK_LEFT,
        "right_down" | "right_up" => VK_RIGHT,
        _ => return None,
    };
    Some((vk, name.ends_with("_down")))
}

fn press_key(pending: &mut Option<u8>, key: u8, send: impl FnOnce(u8, bool) -> bool) -> bool {
    if pending.is_some() || !send(key, true) {
        return false;
    }
    *pending = Some(key);
    true
}

fn release_key(pending: &mut Option<u8>, send: impl FnOnce(u8, bool) -> bool) {
    // The host can reject an edge if the queue is full. Keep ownership until accepted.
    if let Some(key) = *pending
        && send(key, false)
    {
        *pending = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackTarget {
    Settings,
    Pengvin,
    Help,
    SaveLoad,
    Photo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackIntent {
    Native,
    Handoff,
    Confirmation,
}

impl BackIntent {
    fn for_page(target: Option<BackTarget>, confirming: bool) -> Self {
        match target {
            Some(BackTarget::SaveLoad) if confirming => Self::Confirmation,
            Some(_) => Self::Handoff,
            None => Self::Native,
        }
    }

    // Only detach proves a return to Pause. Nested Options may stay attached.
    fn accepted(self, handoff: impl FnOnce()) -> bool {
        if self == Self::Handoff {
            handoff();
        }
        self != Self::Native
    }

    fn diagnostic_press(
        self, send: impl FnOnce() -> bool, handoff: impl FnOnce(),
    ) -> bool {
        if self == Self::Confirmation {
            return false;
        }
        let ok = send();
        if ok {
            self.accepted(handoff);
        }
        ok
    }
}

fn overlay_idle(
    other_visible: bool,
    custom_pengvin_vis: bool,
    pengvin_pill_vis: bool,
    keypad_hint_vis: bool,
) -> bool {
    !other_visible && !custom_pengvin_vis && !pengvin_pill_vis && !keypad_hint_vis
}

#[allow(clippy::too_many_arguments)]
fn keypad_hint_visible(
    keypad_active: bool,
    editor_open: bool,
    pause_open: bool,
    game_active: bool,
    alert_active: bool,
    radio_open: bool,
    weapon_open: bool,
    vehicle_open: bool,
) -> bool {
    keypad_active
        && !editor_open
        && !pause_open
        && !game_active
        && !alert_active
        && !radio_open
        && !weapon_open
        && !vehicle_open
}

fn guard_back(
    target: Option<BackTarget>, expected: Option<BackTarget>, current: bool, covered: bool,
) -> Result<BackTarget, &'static str> {
    if !current {
        return Err("noop:stale");
    }
    if covered {
        return Err("noop:covered");
    }
    let target = target.ok_or("noop:no_custom_menu")?;
    if expected.is_some_and(|page| page != target) {
        return Err("noop:page_changed");
    }
    Ok(target)
}

// Back belongs to the page. Only row actions depend on a current VM snapshot.
fn saveload_action_allowed(action: &LuauAction, current: bool) -> bool {
    current || matches!(action, LuauAction::SaveLoadBack)
}

#[allow(clippy::too_many_arguments)]
fn render_radio_panel(
    luau: &mut LuauRuntime,
    panel: &mut RadioPanel,
    surface: &Overlay,
    fonts: &mut CustomFontCache,
    atlas: &mut svg_atlas::SvgAtlasCache,
    timing: FrameTiming,
    pointer: input::PointerFrame,
    layout: &layout::HudLayout,
    theme: &theme::ResolvedTheme,
    radio: &state::RadioSnapshot,
    vehicle: &state::VehicleSnapshot,
    interactive: bool,
) -> Vec<LuauAction> {
    if interactive && luau.has_radio_hook() && layout.find("radio_panel").is_some_and(|e| e.visible) {
        let (handled, actions) = luau.render_radio(surface, fonts, atlas, timing, pointer, theme, radio, vehicle);
        if handled {
            return actions;
        }
    }
    panel.render_and_interact(luau.keys(), surface, fonts, atlas, pointer, layout, theme, radio,
        &radio.stock_spectrum(), interactive)
        .map(LuauAction::RadioCommand)
        .into_iter()
        .collect()
}

fn photo_action(action: PhotoUiAction) -> Option<LuauAction> {
    Some(match action {
        PhotoUiAction::SelectTab(i) => LuauAction::PhotoSelectTab(i),
        PhotoUiAction::SelectRow(i) => LuauAction::PhotoSelectRow(i),
        PhotoUiAction::StepRow { row, delta } => LuauAction::PhotoStep { row, delta },
        PhotoUiAction::SetFrac { row, frac } => LuauAction::PhotoSetFrac { row, frac },
        PhotoUiAction::ActivateRow(i) => LuauAction::PhotoActivateRow(i),
        PhotoUiAction::Command(name) => LuauAction::PhotoAction(name.into()),
        PhotoUiAction::None | PhotoUiAction::ToggleCustom => return None,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum WarmAsset {
    Png(PathBuf),
    Font(PathBuf),
    Icon(String),
}

#[derive(Default)]
struct PackPrewarmer {
    key: Option<(String, u64)>,
    assets: Vec<WarmAsset>,
    done: usize,
    failed: usize,
    font_bytes: u64,
}

impl PackPrewarmer {
    const LIMIT: usize = 64;

    fn discover(dir: &std::path::Path) -> Vec<WarmAsset> {
        let assets = dir.join("assets");
        if dir.as_os_str().is_empty() || dir.is_symlink() || assets.is_symlink() {
            return Vec::new();
        }
        let Ok(root) = assets.canonicalize() else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(&root) else {
            return Vec::new();
        };
        // Keep only the lexicographically first paths even for very large directories.
        let mut files = std::collections::BTreeSet::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
                continue;
            };
            if !["png", "ttf", "otf"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
                || path.to_str().is_none()
                || !entry.file_type().is_ok_and(|t| t.is_file())
            {
                continue;
            }
            files.insert(path);
            if files.len() > Self::LIMIT {
                files.pop_last();
            }
        }
        files
            .into_iter()
            .map(|path| {
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                {
                    WarmAsset::Png(path)
                } else {
                    WarmAsset::Font(path)
                }
            })
            .collect()
    }

    fn sync(
        &mut self,
        surface: &Overlay,
        id: &str,
        generation: u64,
        dir: &std::path::Path,
        atlas: &svg_atlas::SvgAtlasCache,
    ) -> bool {
        if self
            .key
            .as_ref()
            .is_some_and(|(old, gen_id)| old == id && *gen_id == generation)
        {
            return false;
        }
        // The host cache key omits the generation. Invalidate even on an in-place reload.
        for asset in &self.assets {
            if let WarmAsset::Png(path) = asset
                && let Some(path) = path.to_str()
            {
                surface.image_release(path);
            }
        }
        let mut assets = Self::discover(dir);
        let mut ids: Vec<_> = atlas.icon_ids().collect();
        ids.sort_unstable();
        assets.extend(
            ids.into_iter()
                .take(Self::LIMIT)
                .cloned()
                .map(WarmAsset::Icon),
        );
        *self = Self {
            key: Some((id.to_owned(), generation)),
            assets,
            ..Self::default()
        };
        true
    }

    fn advance(&mut self, mut warm: impl FnMut(&WarmAsset) -> bool) {
        for i in 0..2 {
            let Some(asset) = self.assets.get(self.done) else {
                break;
            };
            let png = matches!(asset, WarmAsset::Png(_));
            if i != 0 && !png {
                break;
            }
            // A malformed asset must not block everything behind it or retry every frame.
            self.failed += usize::from(!warm(asset));
            self.done += 1;
            if !png {
                break;
            }
        }
    }

    fn complete(&self) -> bool {
        self.key.is_some() && self.done == self.assets.len() && self.failed == 0
    }

    fn step(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut svg_atlas::SvgAtlasCache,
        luau: &LuauRuntime,
    ) {
        // Recheck the directory and entry since a hot edit can replace either between frames.
        let regular = |p: &PathBuf| {
            p.parent().is_some_and(|dir| {
                !dir.is_symlink() && !dir.parent().is_some_and(|d| d.is_symlink())
            }) && p.symlink_metadata().is_ok_and(|m| m.is_file())
        };
        let mut font_bytes = self.font_bytes;
        self.advance(|asset| match asset {
            // ModCanvas looks up/decodes before rejecting transparent or clipped items.
            WarmAsset::Png(p) => {
                if !regular(p) {
                    return false;
                }
                let ok = p.to_str().is_some_and(|path| {
                    surface.image(path, -4.0, -4.0, 1.0, 1.0, [1.0, 1.0, 1.0, 0.0])
                });
                // Also warm Luau's sliced/UV canvas cache for backdrop and brush textures.
                if let Some(name) = p.file_name().and_then(|n| n.to_str())
                    && (name.starts_with("brush_")
                        || name.starts_with("ink_mist")
                        || name.starts_with("icon_tab_frame"))
                {
                    let _ = luau.prewarm_canvas_image(surface, &format!("assets/{name}"));
                }
                ok
            }
            WarmAsset::Font(p) => {
                const MAX_FONT_BYTES: u64 = 8 * 1024 * 1024;
                const MAX_TOTAL_FONT_BYTES: u64 = 16 * 1024 * 1024;
                let size = p.symlink_metadata().ok().filter(|m| m.is_file()).map(|m| m.len());
                regular(p)
                    && size.is_some_and(|n| {
                        n <= MAX_FONT_BYTES
                            && font_bytes.saturating_add(n) <= MAX_TOTAL_FONT_BYTES
                    })
                    && std::fs::read(p).is_ok_and(|b| {
                        let ok = fonts.prewarm(b.clone());
                        if ok {
                            font_bytes = font_bytes.saturating_add(b.len() as u64);
                        }
                        ok
                    })
            }
            WarmAsset::Icon(id) => atlas.prewarm_icon(surface, id),
        });
        self.font_bytes = font_bytes;
    }
}

struct RuntimeState {
    keypad: keypad_input::KeypadInput,
    pending_keys: PendingKeys,
    prewarm: PackPrewarmer,
    packs: PackManager,
    editor: HudThemeEditor,
    pause_dashboard: PauseDashboard,
    settings_sidebar: SettingsSidebar,
    custom_settings: CustomSettingsMenu,
    custom_pengvin: CustomPengvinMenu,
    custom_help: CustomHelpMenu,
    custom_saveload: CustomSaveLoadMenu,
    saveload_config: Option<ConfigId>,
    saveload_esc_held: bool,
    quick_select: QuickSelectSnapshot,
    vehicle_menu: Option<VehicleMenuSnapshot>,
    vehicle_menu_generation: u64,
    vehicle_released: bool,
    qs_closing: Option<(QuickSelectOwner, Instant, Instant)>,
    radio_logos: radio_logos::RadioLogos,
    replace_stock_vehicle_menu: bool,
    prompts_bar: PromptsBarSnapshot,
    vehicle_panel: VehicleControlPanel,
    radio_panel: RadioPanel,
    weapon_panel: WeaponPanel,
    modular_hud: ModularHud,
    input: InputRouter,
    game_state: GameStateProvider,
    fonts: CustomFontCache,
    svg_atlas: svg_atlas::SvgAtlasCache,
    luau: LuauRuntime,
    plugins: PluginHostState,
    pending_pack_sync: bool,
    pending_theme_broadcast: bool,
    pending_key_release: Option<u8>,
    diagnostic_escape_held: Option<BackIntent>,
    diagnostic_key: Option<fn(&ViuiMod, u8, bool) -> bool>,
    pending_pause: Option<Request<PauseAction>>,
    pending_game_target: Option<Request<PauseNavTarget>>,
    drawer: PauseDrawer,
    pause_generation: u64,
    last_custom_renderer: Option<(u64, &'static str)>,
    live_pause_rows: Vec<PauseRowInfo>,
    last_pause_rows_poll: Instant,
    pending_help_select: Option<(u32, u32)>,
    custom_alert: CustomAlertModal,
    alert: AlertModalSnapshot,
    pending_alert_respond: Option<(AlertHandle, bool)>,
    alert_respond_deadline: Option<Instant>,
    alert_unresponsive_handle: Option<AlertHandle>,
    saveload: SaveLoadSnapshot,
    pending_saveload: Option<SaveLoadExecRequest>,
    custom_photo: CustomPhotoMenu,
    photo_config: Option<ConfigId>,
    photo_actions: Vec<(u32, LuauAction)>,
    photo_slider_drive: Option<PhotoSliderDrive>,
    photo_zone: Option<Rect>,
    last_photo_dispatch: String,
    pending_settings_tab: Option<usize>,
    pending_settings_mutation: MutationQueue,
    settings_input: SettingsInput,
    pending_qs_focus_slot: Option<usize>,
    pending_qs_activation: Option<Request<WheelActivation>>,
    wheel_generation: u64,
    pending_wheel_activate: Option<PendingWheelActivate>,
    pending_wheel: Option<(u64, QuickSelectAction)>,
    vehicle_input: VehicleInput,
    pending_replace_esc_sync: bool,
    pending_settings_sidebar_sync: bool,
    pending_custom_settings_sync: bool,
    pending_custom_pengvin_sync: bool,
    custom_prompts_bar: bool,
    activity_hud_suspended: bool,
    activity_hud_reason: Option<&'static str>,
    wheel_slowmo_disabled: bool,
    wheel_color_icons: bool,
    wheel_timescale_overridden: bool,
    settings_option_cache: custom_settings::SettingsOptionCache,
    start_instant: Instant,
    last_overlay_instant: Instant,
    overlay_frame: u64,
    tab_passthrough_held: bool,
    tab_passthrough_until: Instant,
    last_minimap_scan: Instant,
    last_settings_poll: Instant,
    last_surface_size: (f32, f32),
    last_hud_vis: bool,
    hud_bleed_during_menu_count: u64,
}

// Both built-in menus lend their snapshots to Luau. Invalidate their interaction
// state together with the generation that authorized the queued native pointers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct TextOwner {
    pengvin: bool,
    generation: u64,
    pack: u64,
}

#[derive(Default)]
struct SettingsInput {
    owner: Option<TextOwner>,
    // Continue consuming repeats and the paired release after the editor closes.
    consumed: [u64; 4],
    // The host expires this block at the end of the first unrenewed tick.
    unblocking: bool,
}

trait TextHost {
    fn focus(&self, active: bool) -> bool;
    fn collect(&self, active: bool);
    fn block(&self);
}

impl TextHost for Host {
    fn focus(&self, active: bool) -> bool {
        self.input().focus(active)
    }
    fn collect(&self, active: bool) {
        self.input().set_want_text(active);
        if active {
            self.input().drain_typed(&mut String::new());
        }
    }
    fn block(&self) {
        self.input().block_title(BLOCK_KEYBOARD);
    }
}

impl SettingsInput {
    fn acquire(&mut self, host: &impl TextHost, owner: TextOwner, access: SettingsAccess) -> bool {
        if !access.allows_text() || self.owner.is_some_and(|o| o != owner) || !host.focus(true) {
            return false;
        }
        if self.owner.is_none() {
            host.collect(true);
        }
        self.owner = Some(owner);
        host.block();
        true
    }

    fn release(&mut self, host: &impl TextHost) -> Option<TextOwner> {
        let owner = self.owner.take()?;
        host.collect(false);
        host.focus(false);
        self.unblocking = true;
        Some(owner)
    }

    fn consume(&mut self, vk: u8, down: bool) -> bool {
        let word = &mut self.consumed[usize::from(vk >> 6)];
        let mask = 1u64 << (vk & 63);
        let taken = *word & mask != 0;
        if !down {
            *word &= !mask;
        } else if self.owner.is_some() {
            *word |= mask;
        }
        taken || self.owner.is_some()
    }
}

#[derive(Default)]
struct SettingsAccess {
    enabled: bool,
    custom: bool,
    focused: bool,
    attached: bool,
    covered: bool,
    alert: bool,
}

impl SettingsAccess {
    fn allows_text(&self) -> bool {
        self.enabled && self.custom && self.focused && self.attached && !self.covered && !self.alert
    }
}

impl RuntimeState {
    fn register_pack_dir(&mut self, dir: &str) -> bool {
        if dir.trim().is_empty() || !self.packs.add_search_dir(PathBuf::from(dir)) {
            return false;
        }
        self.pending_pack_sync = true;
        self.pending_theme_broadcast = true;
        true
    }

    fn settings_menu(&mut self, pengvin: bool) -> &mut CustomSettingsMenu {
        if pengvin { &mut self.custom_pengvin } else { &mut self.custom_settings }
    }

    fn release_text(&mut self, host: &Host) {
        if let Some(owner) = self.settings_input.release(host) {
            self.settings_menu(owner.pengvin).cancel_interaction();
            self.pending_keys = PendingKeys::default();
        }
    }

    fn interrupt_settings(&mut self, host: &Host) {
        self.release_text(host);
        self.custom_settings.cancel_interaction();
        self.custom_pengvin.cancel_interaction();
        self.custom_settings.stop_revert();
        self.custom_pengvin.stop_revert();
        self.pending_settings_tab = None;
        self.pending_settings_mutation.clear();
        if matches!(self.pending_keys.owner, Some(KeyOwner::Settings | KeyOwner::Pengvin)) {
            self.pending_keys = PendingKeys::default();
        }
    }

    fn queue_setting(&mut self, pengvin: bool, mutation: SettingsMutation) {
        let snap = if pengvin { &self.custom_pengvin.snapshot } else { &self.custom_settings.snapshot };
        self.pending_settings_mutation.push(snap, mutation);
    }
}

impl ViuiMod {
    fn settings_access(&self, rt: &RuntimeState) -> SettingsAccess {
        let pengvin = self.hooks.settings_is_pengvin();
        let menu = if pengvin { &rt.custom_pengvin } else { &rt.custom_settings };
        SettingsAccess {
            enabled: self.enabled.load(Ordering::Relaxed),
            custom: menu.enabled,
            focused: self.host.input().window_focused(),
            attached: self.hooks.is_settings_open()
                && menu.snapshot.vm_ptr != 0
                && menu.snapshot.vm_ptr == self.hooks.settings_vm_ptr()
                && menu.snapshot.active_tab == self.hooks.settings_tab_index()
                && menu.snapshot.is_pengvin == pengvin,
            covered: self.hooks.is_settings_modal_open()
                || rt.editor.open
                || self.hooks.is_photo_page_active()
                || self.hooks.is_saveload_page_active(),
            alert: self.hooks.is_alert_active() || rt.alert.active,
        }
    }

    fn text_owner(&self, rt: &RuntimeState) -> TextOwner {
        TextOwner {
            pengvin: self.hooks.settings_is_pengvin(),
            generation: fwui_hooks::settings_list_generation(),
            pack: rt.packs.generation(),
        }
    }

    fn request_text(&self, rt: &mut RuntimeState, request: TextRequest) -> bool {
        if request == TextRequest::Close {
            rt.release_text(&self.host);
            return false;
        }
        let owner = self.text_owner(rt);
        let access = self.settings_access(rt);
        if !rt.settings_input.acquire(&self.host, owner, access) {
            rt.release_text(&self.host);
            return false;
        }
        let menu = rt.settings_menu(owner.pengvin);
        menu.stop_revert();
        if !menu.begin_text(request) {
            rt.release_text(&self.host);
            return false;
        }
        rt.pending_keys = PendingKeys::default();
        rt.pending_settings_tab = None;
        rt.pending_settings_mutation.clear();
        true
    }

    fn sync_text(&self, rt: &mut RuntimeState) {
        let Some(owner) = rt.settings_input.owner else {
            return;
        };
        let access = self.settings_access(rt);
        let current = self.text_owner(rt);
        if !rt.settings_menu(owner.pengvin).text_active() || !rt.settings_input.acquire(&self.host, current, access) {
            rt.interrupt_settings(&self.host);
            return;
        }
        let mut typed = String::new();
        self.host.input().drain_typed(&mut typed);
        rt.settings_menu(owner.pengvin).typed(&typed);
    }

    fn settings_key(&self, rt: &mut RuntimeState, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
        // type_key has already run. Always drain before interpreting this edge,
        // so a fast final digit and Enter are processed in the right order.
        self.sync_text(rt);
        let edge = down && repeats == 0;
        if rt.settings_input.consume(vk, down) {
            if let Some(owner) = rt.settings_input.owner {
                let menu = rt.settings_menu(owner.pengvin);
                let mutation = menu.text_key(vk, modifiers, edge);
                if !menu.text_active() {
                    rt.release_text(&self.host);
                    if vk == VK_TAB && edge {
                        rt.settings_menu(owner.pengvin).traverse(modifiers);
                    }
                }
                if let Some(mutation) = mutation {
                    rt.queue_setting(owner.pengvin, mutation);
                }
            }
            return true;
        }
        if !self.hooks.is_settings_open() || !self.settings_access(rt).allows_text() {
            return false;
        }
        let pengvin = self.hooks.settings_is_pengvin();
        if edge
            && vk == VK_F
            && modifiers & (MOD_CTRL | MOD_ALT) == MOD_CTRL
            && self.request_text(rt, TextRequest::Search)
        {
            return rt.settings_input.consume(vk, down);
        }
        if vk == VK_TAB {
            if edge {
                rt.settings_menu(pengvin).traverse(modifiers);
            }
            return true;
        }
        if edge && matches!(vk, VK_ESCAPE | VK_BACK) {
            rt.interrupt_settings(&self.host);
        }
        false
    }

    fn tick_settings(&self, rt: &mut RuntimeState) {
        let access = self.settings_access(rt);
        if !access.focused || access.covered || access.alert || !self.hooks.is_settings_open() {
            rt.interrupt_settings(&self.host);
            return;
        }
        let pengvin = self.hooks.settings_is_pengvin();
        let mut tab = rt.pending_settings_tab.take();
        if tab.is_some() {
            rt.settings_menu(pengvin).stop_revert();
        } else if access.allows_text()
            && rt.pending_settings_mutation.empty()
            && rt.settings_option_cache.generation() == Some(fwui_hooks::settings_list_generation())
        {
            match rt.settings_menu(pengvin).revert_step() {
                Some(RevertStep::Tab(i)) => tab = Some(i),
                Some(RevertStep::Write(m)) => rt.queue_setting(pengvin, m),
                None => {}
            }
        }
        if let Some(idx) = tab {
            rt.release_text(&self.host);
            rt.pending_settings_mutation.clear();
            if !self.hooks.select_settings_tab(self.host.memory(), idx) {
                rt.settings_menu(pengvin).stop_revert();
                self.host.log(LogLevel::Warn, &format!("viui: Settings tab {idx} selection failed"));
            }
            rt.last_settings_poll = Instant::now() - Duration::from_secs(10);
            return;
        }
        if !access.allows_text() {
            rt.pending_settings_mutation.clear();
            return;
        }
        let enter_blocked = rt.settings_input.owner.is_some()
            || rt.settings_input.unblocking
            || self.host.input().is_key_down(VK_RETURN);
        if let Some(request) = rt.pending_settings_mutation.pop(enter_blocked)
            && rt.validate_active_settings(&self.hooks, fwui_hooks::settings_list_generation())
        {
            let vm = rt.settings_menu(pengvin).snapshot.vm_ptr;
            let mem = self.host.memory();
            let ok = fwui_hooks::with_settings_vm(mem, vm, || {
                if self.hooks.is_settings_modal_open()
                    || self.hooks.is_alert_active()
                    || rt.settings_option_cache.generation() != Some(fwui_hooks::settings_list_generation())
                    || !self.host.input().window_focused()
                {
                    return None;
                }
                Some(request.apply(mem, vm))
            })
            .unwrap_or(false);
            if !ok {
                rt.settings_menu(pengvin).stop_revert();
            }
            self.host.log(LogLevel::Info, &format!("viui: settings_mutate ok={ok} {:?}", request.mutation));
            rt.last_settings_poll = Instant::now() - Duration::from_secs(10);
        }
    }
}

fn validate_settings_generation(
    current: Option<u64>,
    cache: &mut custom_settings::SettingsOptionCache,
    settings: &mut CustomSettingsMenu,
    pengvin: &mut CustomPengvinMenu,
    pending: &mut MutationQueue,
) -> bool {
    if current.is_some() && current == cache.generation() {
        return true;
    }
    cache.clear();
    settings.clear_snapshot();
    pengvin.clear_snapshot();
    pending.clear();
    false
}

impl RuntimeState {
    fn quick_select_allowed(&self, hooks: &HookBridge) -> bool {
        self.game_state.hud.ready
            && self.game_state.hud.gameplay_active
            && hooks.quick_select_ready()
            && !self.activity_hud_suspended
            && !self.editor.open
            && !self.pause_dashboard.force_preview
            && !self.alert.active
            && !self.radio_panel.open
            && !self.vehicle_panel.open
            && !self.weapon_panel.open
            && !hooks.is_pause_root_active()
            && !hooks.is_any_pause_menu_open()
            && !hooks.is_map_open()
            && !transitions::curtain_active()
            && !hooks.is_settings_open()
            && !hooks.is_settings_modal_open()
            && !hooks.is_alert_active()
            && !hooks.is_game_interactive()
            && !hooks.is_help_page_active()
            && !hooks.is_saveload_page_active()
            && !hooks.is_photo_page_active()
    }

    fn quick_select_candidate(&self, page: Option<u32>) -> QuickSelectOwner {
        QuickSelectOwner::classify(page, self.game_state.vehicle.in_vehicle,
            self.weapon_panel.replace_stock_wheel && self.weapon_panel.style() == WeaponStyle::RadialWheel
                && self.quick_select.open,
            self.replace_stock_vehicle_menu && self.vehicle_menu.as_ref().is_some_and(|m| Some(m.page_hash) == page))
    }

    fn quick_select_replacement_enabled(&self, owner: QuickSelectOwner) -> bool {
        match owner {
            QuickSelectOwner::Weapon => {
                self.weapon_panel.replace_stock_wheel && self.weapon_panel.style() == WeaponStyle::RadialWheel
            }
            QuickSelectOwner::Vehicle => self.replace_stock_vehicle_menu,
            QuickSelectOwner::Native => false,
        }
    }

    fn validate_active_settings(&mut self, hooks: &HookBridge, generation: u64) -> bool {
        let snap = if hooks.settings_is_pengvin() {
            &self.custom_pengvin.snapshot
        } else {
            &self.custom_settings.snapshot
        };
        let valid = snap.vm_ptr != 0 && snap.vm_ptr == hooks.settings_vm_ptr()
            && snap.active_tab == hooks.settings_tab_index();
        self.validate_settings(valid.then_some(generation))
    }

    fn validate_settings(&mut self, current: Option<u64>) -> bool {
        validate_settings_generation(
            current, &mut self.settings_option_cache, &mut self.custom_settings,
            &mut self.custom_pengvin, &mut self.pending_settings_mutation,
        )
    }

    fn alert_pill_visible(&self) -> bool {
        !self.editor.open && !self.custom_alert.enabled && self.alert.can_render()
            && self.alert_unresponsive_handle != Some(self.alert.handle)
    }

    fn clear_game_capture(&mut self) {
        if self.luau.game_capture_zone.take().is_some() {
            self.input.set_passive_capture_zone(None);
        }
    }

    fn reset_photo(&mut self) {
        self.photo_actions.clear();
        self.photo_slider_drive = None;
        self.custom_photo.reset_interaction();
        self.photo_zone = None;
        self.luau.photo_capture_zone = None;
    }
}

pub struct ViuiMod {
    spectrum: audio_spectrum::Spectrum,
    host: Host,
    session: usize,
    enabled: AtomicBool,
    hot_reload_enabled: AtomicBool,
    pad_back_held: AtomicUsize,
    hooks: HookBridge,
    rt: Mutex<RuntimeState>,
    sub_handles: Mutex<Vec<Subscription>>,
}

#[derive(Debug, PartialEq, Eq)]
enum SaveLoadExecRequest {
    Select(u32),
    ConfirmPrimary(u32),
    DeleteConfirmed(u32),
}

// Only the host modal can emit DeleteSelected. Never expose this conversion to packs.
fn queued_saveload_action(action: SaveLoadUiAction) -> Option<SaveLoadExecRequest> {
    match action {
        SaveLoadUiAction::SelectSlot(index) => Some(SaveLoadExecRequest::Select(index)),
        SaveLoadUiAction::ConfirmPrimary(slot) => Some(SaveLoadExecRequest::ConfirmPrimary(slot)),
        SaveLoadUiAction::DeleteSelected(slot) => Some(SaveLoadExecRequest::DeleteConfirmed(slot)),
        _ => None,
    }
}

fn request_saveload_action(
    menu: &mut CustomSaveLoadMenu, page: &SaveLoadSnapshot, action: LuauAction,
) -> Option<SaveLoadExecRequest> {
    if menu.has_confirm() {
        return None;
    }
    match action {
        LuauAction::SaveLoadSelect(index) => Some(SaveLoadExecRequest::Select(index)),
        LuauAction::SaveLoadConfirm(slot) => Some(SaveLoadExecRequest::ConfirmPrimary(slot)),
        LuauAction::SaveLoadDelete(slot) => {
            menu.open_delete_confirm_for_slot(page, slot);
            None
        }
        _ => None,
    }
}

fn saveload_key(
    menu: &mut CustomSaveLoadMenu, page: &SaveLoadSnapshot, vk: u8, script_modal: bool,
) -> Option<SaveLoadExecRequest> {
    if script_modal { return None; }
    if menu.has_confirm() {
        match vk {
            VK_ESCAPE => menu.clear_confirm(),
            VK_RETURN => return queued_saveload_action(menu.accept_confirm(page)),
            _ => {}
        }
        return None;
    }
    let idx = page.selected_index;
    match vk {
        VK_UP if idx > 1 => Some(SaveLoadExecRequest::Select(idx - 2)),
        VK_DOWN if idx < page.slot_count => Some(SaveLoadExecRequest::Select(idx)),
        VK_DELETE => queued_saveload_action(menu.open_confirm(page, true)),
        VK_RETURN => queued_saveload_action(menu.open_confirm(page, false)),
        _ => None,
    }
}

fn install_hooks_if_enabled(enabled: bool, install: impl FnOnce()) {
    if enabled {
        install();
    }
}

impl ViuiMod {
    fn sync_submenu_hooks(&self, luau: &LuauRuntime, help_builtin: bool, builtin: bool, photo: bool) {
        self.hooks.set_pack_submenu_hooks(
            true, // Stock Game also replaces the drawer on its first frame.
            luau.has_help_hook() || help_builtin,
            luau.has_saveload_hook() || builtin,
            luau.has_photo_hook() || photo,
        );
    }

    fn set_custom_photo(&self, rt: &mut RuntimeState, enabled: bool) {
        if let Some(id) = rt.photo_config
            && self.host.config().get_bool(id) != enabled
            && !self.host.config().set_bool(id, enabled)
        {
            self.host.log(LogLevel::Warn, "viui: could not persist custom_photo");
        }
        rt.custom_photo.enabled = enabled;
        rt.reset_photo();
        self.sync_submenu_hooks(&rt.luau, rt.custom_help.enabled, rt.custom_saveload.enabled, enabled);
        if !rt.luau.has_photo_hook() {
            self.hooks.set_photo_custom_mode(!rt.editor.open
                && ((rt.alert.is_photo_exit() && self.hooks.is_photo_page_active())
                    || (enabled && !rt.alert.active)));
        }
    }

    fn dispatch_photo(&self, rt: &mut RuntimeState, photo: &PhotoTelemetrySnapshot, action: LuauAction) {
        let mem = self.host.memory();
        let valid = |idx| photo.rows.iter().any(|r| r.index == idx && !r.disabled);
        // Only another amount request for the same row can continue a hold.
        let previous = rt.photo_slider_drive.take();
        if let LuauAction::PhotoStep { row, .. } | LuauAction::PhotoSetFrac { row, .. } = action
            && let Some(snapshot) = photo.rows.iter().find(|r| r.index == row && !r.disabled)
            && self.hooks.photo_row_uses_amount_action(mem, row)
        {
            let goal = match action {
                LuauAction::PhotoStep { delta, .. } if delta != 0 => PhotoSliderGoal::steps(delta),
                LuauAction::PhotoSetFrac { frac, .. } if frac.is_finite() => {
                    PhotoSliderGoal::target(snapshot, frac)
                }
                _ => return,
            };
            let now = Instant::now();
            if let Some(mut drive) = previous.filter(|d| d.matches(photo.active_tab, row)) {
                drive.update(snapshot, goal, now);
                rt.photo_slider_drive = Some(drive);
            } else if self.hooks.photo_select_row(mem, row) {
                rt.photo_slider_drive = Some(PhotoSliderDrive::new(photo.active_tab, snapshot, goal, now));
            } else {
                rt.last_photo_dispatch = format!("slider({row}) focus failed");
            }
            return;
        }
        match action {
            LuauAction::PhotoSelectTab(i) => {
                let ok = self.hooks.photo_select_tab(mem, i);
                rt.last_photo_dispatch = format!("tab({i}) ok={ok}");
            }
            LuauAction::PhotoSelectRow(i) if valid(i) => {
                let ok = self.hooks.photo_select_row(mem, i);
                rt.last_photo_dispatch = format!("row({i}) ok={ok}");
            }
            LuauAction::PhotoStep { row, delta } if valid(row) => {
                let ok = self.hooks.photo_step_row(mem, row, delta);
                rt.last_photo_dispatch = format!("step({row},{delta}) ok={ok}");
            }
            LuauAction::PhotoSetFrac { row, frac } if valid(row) => {
                let ok = self.hooks.photo_set_row_frac(mem, row, frac);
                rt.last_photo_dispatch = format!("set({row},{frac:.3}) ok={ok}");
            }
            LuauAction::PhotoActivateRow(i) if valid(i) => {
                let ok = self.hooks.photo_activate_row(mem, i);
                rt.last_photo_dispatch = format!("activate({i}) ok={ok}");
            }
            LuauAction::PhotoAction(name) => {
                match name.as_str() {
                    "prev_tab" | "next_tab" if photo.tab_count > 0 => {
                        let count = photo.tab_count;
                        let offset = if name == "prev_tab" { count - 1 } else { 1 };
                        let next = (u64::from(photo.active_tab) + u64::from(offset)) % u64::from(count);
                        self.hooks.photo_select_tab(mem, next as u32);
                        return;
                    }
                    "activate" if valid(photo.selected_row as u32) => {
                        let ok = self.hooks.photo_activate_row(mem, photo.selected_row as u32);
                        rt.last_photo_dispatch = format!("activate({}) ok={ok}", photo.selected_row);
                        return;
                    }
                    _ => rt.last_photo_dispatch = format!("{name}: native input required"),
                }
            }
            _ => {}
        }
    }

    fn tick_photo_slider(&self, rt: &mut RuntimeState) {
        let Some(drive) = rt.photo_slider_drive.as_mut() else { return };
        let row = drive.row;
        let mem = self.host.memory();
        // Focus notifications can rebuild the grid. Sample again before sending input.
        let photo = self.hooks.photo_telemetry(mem);
        if self.hooks.photo_controls_blocked() || !self.hooks.photo_row_uses_amount_action(mem, row) {
            rt.photo_slider_drive = None;
            rt.last_photo_dispatch = format!("slider({row}) blocked");
            return;
        }
        rt.last_photo_dispatch = match drive.tick(&photo, Instant::now()) {
            PhotoSliderTick::WaitForFocus => format!("slider({row}) focusing"),
            PhotoSliderTick::Step(dir) => {
                let ok = self.hooks.photo_drive_amount(mem, self.host.natives(), dir);
                if !ok { rt.photo_slider_drive = None; }
                format!("amount({row},{dir}) ok={ok}")
            }
            PhotoSliderTick::Stop(reason) => {
                rt.photo_slider_drive = None;
                format!("slider({row}) {reason}")
            }
        };
    }

    fn set_custom_saveload(&self, rt: &mut RuntimeState, enabled: bool) {
        if let Some(id) = rt.saveload_config
            && self.host.config().get_bool(id) != enabled
            && !self.host.config().set_bool(id, enabled)
        {
            self.host.log(LogLevel::Warn, "viui: could not persist custom_saveload");
        }
        rt.custom_saveload.enabled = enabled;
        rt.custom_saveload.clear_confirm();
        self.sync_submenu_hooks(&rt.luau, rt.custom_help.enabled, enabled, rt.custom_photo.enabled);
        if !rt.luau.has_saveload_hook() {
            rt.pending_saveload = None;
            self.hooks.set_saveload_custom_mode(enabled && !rt.alert.active && !self.hooks.saveload_covered());
        }
    }

    fn eval_tab_prompt_state(
        &self,
        rt: &RuntimeState,
    ) -> (bool, bool, bool, fwui_hooks::PromptDiagnostics) {
        let prompts = self.hooks.inspect_prompts(self.host.memory());
        let trunk_prompt = prompts.trunk_prompt_active;
        let wheel_prompt = prompts.wheel_prompt_active;
        let prompt_active = prompts.tab_prompt_active;
        let near_trunk = rt.game_state.weapons.near_trunk || rt.game_state.weapons.trunk_door_open;
        let effective_trunk_prompt =
            trunk_prompt || (near_trunk && (wheel_prompt || prompt_active));
        let passthrough_prompt = prompt_active && !effective_trunk_prompt && !wheel_prompt;
        let native_wheel = self.hooks.is_native_wheel_active(self.host.memory());
        (
            effective_trunk_prompt,
            passthrough_prompt,
            native_wheel,
            prompts,
        )
    }

    fn release_input(&self, rt: &mut RuntimeState) {
        if let Some(send) = rt.diagnostic_key {
            release_key(&mut rt.pending_key_release, |vk, down| send(self, vk, down));
            if rt.pending_key_release.is_none() { rt.diagnostic_key = None; }
        }
    }

    fn finish_resume(&self, rt: &mut RuntimeState, generation: u64, rc: u32) {
        let accepted = rt.drawer.finish_resume(generation, rc);
        if !accepted && generation == transitions::generation() {
            // Relinquish presentation and all input until the page changes. Another
            // render must not reclaim focus or submit the rejected action again.
            self.hooks.set_pause_yielding(true);
            rt.pending_keys = PendingKeys::default();
            rt.input.set_passive_capture_zone(None);
            rt.input.sync_arbitration(self.host.input(), InputMode::HudPassive, false);
        }
        self.host.log(
            if accepted { LogLevel::Info } else { LogLevel::Warn },
            &format!("viui: pause resume accepted={accepted} rc={rc}"),
        );
    }

    fn sync_pause_mode(&self, rt: &mut RuntimeState) {
        rt.pending_replace_esc_sync = false;
        rt.pending_pause = None;
        rt.pending_game_target = None;
        let replace = rt.drawer.switch_mode(&rt.pause_dashboard, &mut rt.luau, &mut rt.input);
        self.hooks.set_pause_yielding(true);
        HookBridge::set_pause_subdrawer_active(false);
        self.hooks.set_replace_esc_menu(replace, self.host.memory());
        if !rt.pause_dashboard.enabled {
            rt.pause_dashboard.force_preview = false;
        }
    }

    fn request_drawer_cancel(&self, rt: &mut RuntimeState) {
        rt.drawer.cancel(Instant::now());
        rt.pending_pause = None;
        rt.pending_game_target = None;
        rt.clear_game_capture();
        self.hooks.set_pause_yielding(true);
    }

    fn back_target(
        &self, rt: &RuntimeState, generation: u64, expected: Option<BackTarget>,
    ) -> Result<BackTarget, &'static str> {
        if !self.enabled.load(Ordering::Relaxed) {
            return Err("noop:disabled");
        }
        let target = if self.hooks.is_saveload_page_active() {
            self.hooks.is_saveload_custom().then_some(BackTarget::SaveLoad)
        } else if self.hooks.is_help_page_active() {
            self.hooks.is_help_custom().then_some(BackTarget::Help)
        } else if self.hooks.is_photo_page_active() {
            self.hooks.is_photo_custom().then_some(BackTarget::Photo)
        } else if self.hooks.is_settings_open() {
            if self.hooks.settings_is_pengvin() {
                (rt.custom_pengvin.enabled && self.hooks.is_pengvin_custom()).then_some(BackTarget::Pengvin)
            } else {
                rt.custom_settings.enabled.then_some(BackTarget::Settings)
            }
        } else {
            None
        };
        let covered = rt.editor.open || rt.alert.active || self.hooks.is_alert_active()
            || self.hooks.is_map_open()
            || (matches!(target, Some(BackTarget::Settings | BackTarget::Pengvin))
                && self.hooks.is_settings_modal_open())
            || (target == Some(BackTarget::Help) && !self.hooks.is_help_topmost())
            || (self.hooks.is_saveload_page_active() && self.hooks.saveload_covered());
        guard_back(target, expected, generation == transitions::generation(), covered)
    }

    fn back_intent(&self, rt: &mut RuntimeState) -> BackIntent {
        let target = self.back_target(rt, transitions::generation(), None).ok();
        let confirming = target == Some(BackTarget::SaveLoad)
            && (rt.custom_saveload.has_confirm() || rt.luau.saveload_has_confirm() != Ok(false));
        BackIntent::for_page(target, confirming)
    }

    fn refresh_back_intent(&self, rt: &mut RuntimeState) -> bool {
        self.back_intent(rt).accepted(transitions::handoff)
    }

    fn diagnostic_escape(&self, rt: &mut RuntimeState, hold: bool) -> bool {
        if rt.pending_key_release.is_some() || rt.diagnostic_escape_held.is_some() {
            return false;
        }
        let generation = transitions::generation();
        let intent = self.back_intent(rt);
        let send = |m: &ViuiMod, key, down| m.host.input().inject_key(key, down);
        let ok = if intent == BackIntent::Confirmation {
            rt.pending_saveload = None;
            if rt.custom_saveload.has_confirm() {
                rt.custom_saveload.clear_confirm();
                true
            } else {
                rt.luau.dismiss_saveload_confirm() == Ok(true)
            }
        } else {
            intent.diagnostic_press(
                || if hold {
                    send(self, VK_ESCAPE, true)
                } else {
                    press_key(&mut rt.pending_key_release, VK_ESCAPE, |key, down| send(self, key, down))
                },
                || if generation == transitions::generation() { transitions::handoff(); },
            )
        };
        if ok && hold {
            // A locally dismissed modal owns repeats and release as well.
            rt.diagnostic_escape_held = Some(intent);
        } else if ok && intent != BackIntent::Confirmation {
            rt.diagnostic_key = Some(send);
        }
        ok
    }

    fn ui_back(&self, rt: &mut RuntimeState, generation: u64, expected: Option<BackTarget>) -> &'static str {
        let target = match self.back_target(rt, generation, expected) {
            Ok(target) => target,
            Err(reason) => return reason,
        };
        match target {
            BackTarget::Settings | BackTarget::Pengvin => {
                rt.pending_settings_tab = None;
                rt.pending_settings_mutation.clear();
                if target == BackTarget::Pengvin && !rt.custom_pengvin.text_active()
                    && let Some(back) = custom_pengvin::mods_back(&rt.custom_pengvin.snapshot) {
                    rt.queue_setting(true, back);
                    return "queued:mods_back";
                }
                "noop:settings_native_back"
            }
            BackTarget::Help => {
                rt.pending_help_select = None;
                "noop:help_native_back"
            }
            BackTarget::SaveLoad => {
                rt.pending_saveload = None;
                if rt.custom_saveload.has_confirm() {
                    rt.custom_saveload.clear_confirm();
                    return "ok:saveload";
                }
                match rt.luau.dismiss_saveload_confirm() {
                    Ok(true) => "ok:saveload",
                    Ok(false) => "noop:saveload_native_back",
                    Err(()) => "noop:script_error",
                }
            }
            BackTarget::Photo => "noop:photo_native_back",
        }
    }

    fn reconcile_pause_drawer(&self, rt: &mut RuntimeState) {
        // Poll without opting in to pad-key callbacks or consuming native navigation.
        let buttons = self.host.input().pad_state(0).map_or(0, |pad| pad.buttons);
        let cancel = rt.drawer.pad_cancel_edge(buttons);
        let observation = self.hooks.observe_pause_drawer();
        if cancel && !rt.editor.open {
            rt.pending_game_target = None;
            if observation == PauseDrawerObservation::Game && self.hooks.is_game_interactive() {
                self.request_drawer_cancel(rt);
            }
        }
        let owned = self.hooks.is_pause_subdrawer_active();
        let decision = rt.drawer.reconcile(observation, owned, Instant::now());
        self.hooks.set_pause_yielding(decision.yielding);
        if decision.owned != owned {
            HookBridge::set_pause_subdrawer_active(decision.owned);
        }
        if !self.hooks.is_game_interactive() || rt.editor.open
            || !rt.pause_dashboard.enabled || !rt.pause_dashboard.replace_stock
        {
            rt.clear_game_capture();
            self.hooks.set_game_custom_mode(false);
        }
    }

    fn tick_pause(&self, rt: &mut RuntimeState, root: bool, game: bool) {
        let generation = transitions::generation();
        let mem = self.host.memory();
        // Never dispatch from the display cache. Reconcile idle rows periodically.
        if (root || game) && (rt.pause_generation != generation
            || rt.live_pause_rows.is_empty()
            || rt.last_pause_rows_poll.elapsed() >= Duration::from_millis(75))
        {
            rt.pause_generation = generation;
            rt.pause_dashboard.provider = self.hooks.pause_provider(mem);
            (rt.live_pause_rows, rt.pause_dashboard.activity) =
                self.hooks.pause_rows_with_provider(mem, rt.pause_dashboard.provider);
            if root && !game {
                rt.pause_dashboard.remember_parent(&rt.live_pause_rows);
            }
            rt.last_pause_rows_poll = Instant::now();
        }
        if rt.pending_game_target.is_some() {
            // Yielding disables both interaction flags while the same Pause page stays attached.
            let compatible = !rt.editor.open && !rt.alert.active
                && self.hooks.is_any_pause_menu_open()
                && !self.hooks.is_map_open() && !self.hooks.is_settings_open()
                && !self.hooks.is_saveload_page_active() && !self.hooks.is_help_page_active()
                && !self.hooks.is_photo_page_active()
                && game_target_compatible(game, rt.pending_pause.as_ref().map(|req| &req.action), &rt.drawer.pending);
            if let Some(row) = advance_game_target(
                &mut rt.pending_game_target, compatible, game && rt.pending_pause.is_none(),
                &rt.live_pause_rows, Instant::now(),
            ) {
                rt.pending_pause = Some(Request::new(generation, PauseAction::Row { row, from_game: true }));
            }
        }
        if !root && !game {
            rt.live_pause_rows.clear();
            rt.pause_dashboard.activity = PauseActivitySnapshot::default();
            rt.pause_dashboard.provider = None;
            rt.pause_dashboard.reset_focus();
            rt.pending_pause = None;
            return;
        }
        let Some(mut req) = rt.pending_pause.take() else {
            return;
        };
        let from_game = matches!(
            req.action,
            PauseAction::Row {
                from_game: true,
                ..
            }
        );
        let owner_active = if from_game { game } else { root };
        if req.generation != generation
            || generation != transitions::generation()
            || !owner_active
            || rt.editor.open
            || rt.alert.active
        {
            return;
        }
        if !req.current(generation) {
            let detail = match &req.action {
                PauseAction::Enter(row) if rt.live_pause_rows.iter().any(|r| same_row(row, r)) => {
                    self.hooks
                        .diagnose_pause_focus(mem, row.grid_ptr, row.item_ptr)
                }
                PauseAction::Resume => {
                    // The native flow never became available. Restore the stock escape path.
                    self.finish_resume(rt, generation, 0);
                    "resume flow unavailable".to_owned()
                }
                _ => "no matching active flow".to_owned(),
            };
            self.host.log(
                LogLevel::Warn,
                &format!(
                    "viui: pause request expired ({detail}) focus_held={} win_focused={} pending_key={:?}",
                    self.host.input().focus_held(),
                    self.host.input().window_focused(),
                    rt.pending_key_release,
                ),
            );
            return;
        }

        // Game has no top-level flow event. Request focus once on a live,
        // visible core row. Accept requires the whole focus chain to agree.
        let target = match &req.action {
            PauseAction::Navigate(t) => {
                if rt.pause_dashboard.provider.and_then(|p| p.available(*t)) == Some(false) {
                    return;
                }
                if root && !game && is_game_subdrawer_target(*t) {
                    // Never fire Save/Load/New directly from Pause Root; enter native Game first.
                    let mut pending = Request::new(generation, *t);
                    pending.deadline = Instant::now() + Duration::from_millis(2500);
                    rt.pending_game_target = Some(pending);
                    req.action = PauseAction::Navigate(PauseNavTarget::Game);
                    Some(PauseNavTarget::Game)
                } else {
                    if let Some(action) = game_subdrawer_action(*t)
                        && let Some(live) = rt
                            .live_pause_rows
                            .iter()
                            .find(|r| r.kind == PauseRowKind::GameSubdrawer && r.game_action == Some(action))
                        && !live.actionable()
                    {
                        return;
                    }
                    Some(*t)
                }
            }
            PauseAction::Row { row, .. } if row.kind == PauseRowKind::Core => {
                fwui_hooks::core_pause_target(row.id)
            }
            _ => None,
        };
        let row = match &req.action {
            PauseAction::Row { row, .. } | PauseAction::Enter(row) => {
                if !row.actionable() {
                    return;
                }
                let Some(live) = rt.live_pause_rows.iter().find(|r| same_row(row, r)) else {
                    return;
                };
                Some(live)
            }
            PauseAction::Navigate(t)
                if !matches!(
                    t,
                    PauseNavTarget::SaveGame | PauseNavTarget::LoadGame | PauseNavTarget::NewGame
                ) =>
            {
                let Some(live) = rt.live_pause_rows.iter().find(|r| {
                    r.kind == PauseRowKind::Core
                        && fwui_hooks::core_pause_target(r.id) == Some(*t)
                        && r.actionable()
                }) else {
                    rt.pending_pause = Some(req);
                    return;
                };
                Some(live)
            }
            _ => None,
        };
        if let Some(row) = row
            && row.game_accept()
            && target == Some(PauseNavTarget::Game)
        {
            req.action = PauseAction::Enter(row.clone());
        }
        if let PauseAction::Enter(row) = &req.action {
            if !self
                .hooks
                .is_pause_node_focused(mem, row.grid_ptr, row.item_ptr)
            {
                let _ = self.hooks.focus_pause_node(mem, row.grid_ptr, row.item_ptr);
                if !self.hooks.is_pause_node_focused(mem, row.grid_ptr, row.item_ptr) {
                    rt.pending_pause = Some(req);
                    return;
                }
            }
            if req.current(transitions::generation()) && row.game_accept()
                && self.hooks.is_pause_root_active()
                && self.hooks.dispatch_pause_accept(mem, row).0
            {
                // Reconcile claims the drawer only after observing the native Game page.
                rt.drawer.pending = DrawerPending::Entry(Instant::now() + DRAWER_TIMEOUT);
                self.hooks.set_pause_yielding(true);
                rt.input.set_passive_capture_zone(None);
                self.hooks.apply_pause_visibility();
            } else {
                rt.pending_game_target = None;
            }
            return;
        }

        if !req.current(transitions::generation()) {
            return;
        }
        // Only cancel acceleration for non-custom destinations (Map/New/Exit);
        // Resume and custom submenus keep their respective handoff windows armed.
        let keep_handoff = !matches!(target, Some(PauseNavTarget::Map | PauseNavTarget::NewGame | PauseNavTarget::ExitGame));
        if !keep_handoff {
            transitions::cancel();
        }
        let (ok, rc, sent) = match &req.action {
            PauseAction::Resume => {
                rt.pending_game_target = None;
                transitions::clear_curtain();
                transitions::close_handoff();
                let rc = self.hooks.resume_pause_menu_diag(mem);
                if rc != 1 {
                    transitions::cancel_close();
                }
                self.finish_resume(rt, generation, rc);
                return;
            }
            PauseAction::Row { .. } if row.is_some_and(|r| r.kind == PauseRowKind::Mission) => {
                let (invoked, ret) = self.hooks.dispatch_pause_accept(mem, row.unwrap());
                // Never replay a mission request, including a failed live validation.
                (invoked, ret, true)
            }
            PauseAction::Row { .. } | PauseAction::Navigate(_) => {
                let (ok, rc, event) = if let Some(row) = row {
                    if row.event_hash == 0 {
                        rt.pending_pause = Some(req);
                        return;
                    }
                    self.hooks.activate_pause_row_diag(mem, row)
                } else if let Some(t) = target {
                    self.hooks.activate_pause_target_diag(mem, t)
                } else {
                    return;
                };
                (ok, rc, event != 0)
            }
            PauseAction::Enter(_) => return,
        };
        if !sent {
            rt.pending_pause = Some(req);
        } else {
            if !ok {
                transitions::cancel();
            }
            // A rejected dispatch is final too. Never replay a native action.
            self.host.log(
                if ok { LogLevel::Info } else { LogLevel::Warn },
                &format!("viui: pause dispatch target={target:?} ok={ok} rc={rc}"),
            );
        }
    }

    fn sync_panel_input(&self, rt: &mut RuntimeState) {
        if self.enabled.load(Ordering::Relaxed) {
            let mode = self.current_input_mode(rt);
            rt.input.sync_arbitration(self.host.input(), mode, rt.plugins.keep_cursor_visible);
        }
    }

    // The host filters console keys before mod dispatch. Also exclude passive
    // pages that handle keyboard input without claiming a modal cursor.
    fn keypad_free(&self, rt: &RuntimeState) -> bool {
        self.enabled.load(Ordering::Relaxed)
            && rt.settings_input.owner.is_none()
            && !rt.editor.open && !rt.alert.active && !self.hooks.is_alert_active()
            && !self.hooks.is_any_pause_menu_open() && !self.hooks.is_map_open()
            && !rt.pause_dashboard.force_preview && !transitions::curtain_active()
            && !rt.quick_select.open && rt.vehicle_menu.is_none()
            && !rt.weapon_panel.open && !rt.radio_panel.open && !rt.vehicle_panel.open
            && rt.input.keypad_available(
                self.host.input().window_focused(),
                self.host.input().focus_held(),
                rt.plugins.input_mode(InputMode::HudPassive),
            )
    }

    fn keypad_key(&self, rt: &mut RuntimeState, vk: u8, down: bool, repeats: u16, diagnostic: bool) -> bool {
        if !keypad_input::mapped(vk) {
            return false;
        }
        let free = self.keypad_free(rt);
        rt.keypad.key(vk, down, repeats, free, diagnostic)
    }

    fn current_input_mode(&self, rt: &RuntimeState) -> InputMode {
        if rt.editor.open {
            return InputMode::ModalCursor;
        }
        if self.hooks.is_alert_active() {
            return if self.hooks.is_alert_custom() && rt.alert.can_render() {
                InputMode::HoldWheel
            } else {
                InputMode::HudPassive
            };
        }
        if self.hooks.is_photo_page_active() {
            return InputMode::HudPassive;
        }
        if self.hooks.is_saveload_page_active() {
            return if !self.hooks.saveload_covered() && (self.hooks.is_saveload_custom()
                || (!rt.luau.has_saveload_hook() && rt.custom_saveload.enabled)) {
                InputMode::HoldWheel
            } else {
                InputMode::HudPassive
            };
        }
        // Keyboard edges are routed separately. Native Back stays available for nested pages.
        if self.hooks.is_settings_open() {
            let custom = if self.hooks.settings_is_pengvin() {
                rt.custom_pengvin.enabled
            } else {
                rt.custom_settings.enabled
            };
            return if rt.settings_input.owner.is_some() {
                InputMode::ModalCursor
            } else if custom && !self.hooks.is_settings_modal_open() {
                InputMode::HoldWheel
            } else {
                InputMode::HudPassive
            };
        }
        if rt.drawer.rejected_resume == Some(transitions::generation()) {
            return InputMode::HudPassive;
        }
        if self.hooks.is_game_interactive() || self.hooks.is_help_page_active() {
            return if self.hooks.is_game_interactive() || self.hooks.is_help_custom() {
                InputMode::HoldWheel
            } else {
                InputMode::HudPassive
            };
        }
        let mode = if Self::quick_owner(rt).is_some() {
            InputMode::HoldWheel
        } else if self.pause_interactive(rt) {
            InputMode::ModalCursor
        } else {
            InputMode::HudPassive
        };
        rt.plugins.input_mode(mode)
    }

    fn quick_owner(rt: &RuntimeState) -> Option<&'static str> {
        if rt.weapon_panel.is_visibly_open()
            || (rt.quick_select.open && rt.luau.wheel_accepted && rt.luau.wheel_fx().free_cursor)
        {
            Some("wheel")
        } else if rt.radio_panel.open
            && rt.packs.active_pack().layout.find("radio_panel").is_none_or(|e| e.visible)
        {
            Some("radio")
        } else if rt.vehicle_panel.open
            || rt.vehicle_menu.as_ref().is_some_and(|m| m.page_hash == vehicle_menu::MAIN_PAGE)
        {
            Some("vehicle")
        } else {
            None
        }
    }

    fn pause_interactive(&self, rt: &RuntimeState) -> bool {
        !pause_yielding_focus(&rt.pending_pause)
            && ((rt.pause_dashboard.force_preview && !self.hooks.is_any_pause_menu_open())
                || (rt.pause_dashboard.replace_stock
                    && rt.pause_dashboard.enabled
                    && self.hooks.is_pause_root_active()))
    }

    fn focus_state(&self, rt: &RuntimeState, mode: InputMode) -> FocusState {
        if !self.enabled.load(Ordering::Relaxed) || !self.host.input().window_focused() {
            return FocusState::default();
        }
        let owner = if self.hooks.is_alert_active() {
            Some("alert")
        } else if self.hooks.is_saveload_page_active() && !self.hooks.saveload_covered() {
            Some("saveload")
        } else if self.hooks.is_photo_page_active() {
            Some("photo")
        } else if self.hooks.is_help_page_active() {
            Some("help")
        } else if self.hooks.is_settings_open() {
            Some(if self.hooks.settings_is_pengvin() { "pengvin" } else { "settings" })
        } else if self.hooks.is_game_interactive() || self.pause_interactive(rt) {
            Some("pause")
        } else if rt.editor.open {
            Some("editor")
        } else {
            Self::quick_owner(rt)
        };
        FocusState::from_mode(mode, owner)
    }

    fn publish_state(&self, mut rt: std::sync::MutexGuard<'_, RuntimeState>, mode: InputMode) {
        let pack = rt.packs.active_pack();
        let state = ViuiStateSnapshot {
            enabled: self.enabled.load(Ordering::Relaxed),
            theme: pack.snapshot(),
            hud: rt.modular_hud.mode.snapshot(&rt.game_state.hud),
            layout: pack.layout.state_snapshots(),
        };
        let focus = self.focus_state(&rt, mode);
        let batch = rt.plugins.collect_events(state, focus);
        // Delivery is synchronous. Callbacks may immediately query or remove panels.
        drop(rt);
        if batch.publish(|topic, payload| self.emit_plugin_event(topic, payload)) {
            static LAST_DROP: Mutex<Option<Instant>> = Mutex::new(None);
            warn_throttled(&self.host, &LAST_DROP, "viui: dropped state payload exceeding 32 KiB");
        }
    }

    fn sync_hooks(&self, rt: &mut RuntimeState) -> Option<String> {
        let resolved = rt.packs.active_pack().theme.resolve();
        self.hooks
            .sync_pack(&resolved, &rt.packs.active_pack().layout, self.host.memory());
        rt.pending_pack_sync = false;
        if !rt.pending_theme_broadcast {
            return None;
        }
        rt.pending_theme_broadcast = false;
        match serde_json::to_string(&rt.packs.active_pack().snapshot()) {
            Ok(payload) => Some(payload),
            Err(err) => {
                self.host.log(LogLevel::Warn, &format!("viui: theme event serialization failed: {err}"));
                None
            }
        }
    }

    fn emit_plugin_event(&self, topic: &str, payload: &str) {
        if !self.host.events().emit(topic, payload, EVENT_EXCLUDE_SELF) {
            self.host.log(LogLevel::Warn, &format!("viui: failed to emit {topic}"));
        }
    }

    fn toggle_editor(&self) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut rt) = self.rt.lock() {
            if rt.settings_input.owner.is_some() { return; }
            let opened = rt.editor.toggle();
            self.host.log(
                LogLevel::Info,
                &format!(
                    "viui: HUD & Theme Editor {}",
                    if opened { "opened" } else { "closed" }
                ),
            );
        }
    }

    fn toggle_vehicle_panel(&self) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut rt) = self.rt.lock() {
            if rt.settings_input.owner.is_some() { return; }
            let opened = rt.vehicle_panel.toggle();
            if opened {
                rt.radio_panel.close();
                rt.weapon_panel.close();
            }
            self.host.log(
                LogLevel::Info,
                &format!(
                    "viui: Interactive Vehicle Panel {}",
                    if opened { "opened" } else { "closed" }
                ),
            );
        }
    }

    fn toggle_radio_panel(&self) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut rt) = self.rt.lock() {
            if rt.settings_input.owner.is_some() { return; }
            if self.hooks.quick_select_owner() == QuickSelectOwner::Vehicle
                && rt.vehicle_menu.is_some()
            {
                self.host.log(LogLevel::Info, "viui: use stock tab controls during vehicle quick select");
                return;
            }
            let opened = rt.radio_panel.toggle();
            if opened {
                rt.vehicle_panel.close();
                rt.weapon_panel.close();
            }
            self.host.log(
                LogLevel::Info,
                &format!(
                    "viui: PC Radio Interface {}",
                    if opened { "opened" } else { "closed" }
                ),
            );
        }
    }

    fn toggle_weapon_panel(&self) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut rt) = self.rt.lock() {
            if rt.settings_input.owner.is_some() { return; }
            let opened = rt.weapon_panel.toggle();
            if opened {
                rt.vehicle_panel.close();
                rt.radio_panel.close();
            }
            self.host.log(
                LogLevel::Info,
                &format!(
                    "viui: PC Weapon Hotbar {}",
                    if opened { "opened" } else { "closed" }
                ),
            );
        }
    }

    fn next_pack(&self) {
        if let Ok(mut rt) = self.rt.lock()
            && rt.packs.select_next_pack()
        {
            rt.pending_pack_sync = true;
            rt.pending_theme_broadcast = true;
            let name = rt.packs.active_pack().manifest.name.clone();
            self.host.toast(&format!("VIUI Pack: {name}"), 2200);
        }
    }
}

impl ViuiMod {
    /// Initialize once per session, while pre-boot staging is available.
    pub fn init(backend: Arc<dyn HostBackend>) -> Result<Arc<Self>, String> {
        let _init_guard = InitGuard::acquire()?;
        let host = Host(backend);
        let data_dir = host.paths().data_dir.clone();
        let radio_panel = RadioPanel::new(&data_dir);
        let game_state = GameStateProvider::with_library(data_dir.join("radio_library.toml"));
        let radio_logos = radio_logos::RadioLogos::new(data_dir.join("cache/radio_logos"));
        let svg_atlas = radio_logos.atlas();
        let packs = PackManager::with_drop_in(data_dir, host.paths().packs_dir.clone());
        let active_name = packs.active_pack().manifest.name.clone();
        let hooks = HookBridge::new(host.clone());
        // Stage the inside-channel radio volume hook before boot.
        hooks.install_radio_volume_hook(&host);
        host.log(
            LogLevel::Info,
            &format!(
                "viui v{} initialized (active pack='{}', {} packs loaded, Shift+F8=Editor, Shift+F9=Vehicle, F10=Radio, Shift+F10=Weapons)",
                env!("CARGO_PKG_VERSION"),
                active_name,
                packs.packs().len()
            ),
        );

        let mut custom_pengvin = CustomPengvinMenu::default();
        custom_pengvin.enabled = host.capabilities().pengvin_settings;
        hooks.set_pengvin_custom_mode(custom_pengvin.enabled, host.memory());
        Ok(Arc::new(Self {
            session: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            spectrum: audio_spectrum::Spectrum::new(),
            host,
            enabled: AtomicBool::new(true),
            hot_reload_enabled: AtomicBool::new(true),
            pad_back_held: AtomicUsize::new(0),
            hooks,
            rt: Mutex::new(RuntimeState {
                keypad: keypad_input::KeypadInput::default(),
                pending_keys: PendingKeys::default(),
                prewarm: PackPrewarmer::default(),
                packs,
                editor: HudThemeEditor::default(),
                pause_dashboard: PauseDashboard::new(true, true),
                settings_sidebar: SettingsSidebar::default(),
                custom_settings: CustomSettingsMenu::default(),
                custom_pengvin,
                custom_help: CustomHelpMenu::default(),
                custom_saveload: CustomSaveLoadMenu::default(),
                saveload_config: None,
                saveload_esc_held: false,
                quick_select: QuickSelectSnapshot::default(),
                vehicle_menu: None,
                vehicle_menu_generation: 0,
                vehicle_released: false,
                qs_closing: None,
                radio_logos,
                replace_stock_vehicle_menu: true,
                prompts_bar: PromptsBarSnapshot::default(),
                vehicle_panel: VehicleControlPanel::default(),
                radio_panel,
                weapon_panel: WeaponPanel::default(),
                modular_hud: ModularHud::default(),
                input: InputRouter::default(),
                game_state,
                fonts: CustomFontCache::default(),
                svg_atlas,
                luau: LuauRuntime::default(),
                plugins: PluginHostState::default(),
                pending_pack_sync: true,
                pending_theme_broadcast: true,
                pending_key_release: None,
                diagnostic_escape_held: None,
                diagnostic_key: None,
                pending_pause: None,
                pending_game_target: None,
                drawer: PauseDrawer::default(),
                pause_generation: 0,
                last_custom_renderer: None,
                live_pause_rows: Vec::new(),
                last_pause_rows_poll: Instant::now() - Duration::from_secs(10),
                pending_help_select: None,
                custom_alert: CustomAlertModal::default(),
                alert: AlertModalSnapshot::default(),
                pending_alert_respond: None,
                alert_respond_deadline: None,
                alert_unresponsive_handle: None,
                saveload: SaveLoadSnapshot::default(),
                pending_saveload: None,
                custom_photo: CustomPhotoMenu::default(),
                photo_config: None,
                photo_actions: Vec::new(),
                photo_slider_drive: None,
                photo_zone: None,
                last_photo_dispatch: String::new(),
                pending_settings_tab: None,
                pending_settings_mutation: MutationQueue::default(),
                settings_input: SettingsInput::default(),
                pending_qs_focus_slot: None,
                pending_qs_activation: None,
                wheel_generation: 0,
                pending_wheel_activate: None,
                pending_wheel: None,
                vehicle_input: VehicleInput::default(),
                pending_replace_esc_sync: false,
                pending_settings_sidebar_sync: false,
                pending_custom_settings_sync: false,
                pending_custom_pengvin_sync: false,
                custom_prompts_bar: false,
                activity_hud_suspended: false,
                activity_hud_reason: None,
                wheel_slowmo_disabled: false,
                wheel_color_icons: false,
                wheel_timescale_overridden: false,
                settings_option_cache: custom_settings::SettingsOptionCache::default(),
                start_instant: Instant::now(),
                last_overlay_instant: Instant::now(),
                overlay_frame: 0,
                tab_passthrough_held: false,
                tab_passthrough_until: Instant::now() - Duration::from_secs(10),
                last_minimap_scan: Instant::now() - Duration::from_secs(10),
                last_settings_poll: Instant::now() - Duration::from_secs(10),
                last_surface_size: (1280.0, 720.0),
                last_hud_vis: false,
                hud_bleed_during_menu_count: 0,
            }),
            sub_handles: Mutex::new(Vec::new()),
        }))
    }

    pub fn register(self: &Arc<Self>) -> Result<(), String> {
        let host = &self.host;
        let user = self.session;
        {
            let mut active = LIVE_INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
            if active.strong_count() != 0 {
                return Err("viui already registered".into());
            }
            *active = Arc::downgrade(self);
        }

        // Mod Menu settings.
        let cfg = host.config();
        if let Some(enabled_id) = cfg.register_bool(
            "enabled",
            "Enabled",
            "Enable VIUI theme/layout hooks and interactive panels.",
            true,
            Some(on_enabled_change),
            user,
        ) {
            let val = cfg.get_bool(enabled_id);
            self.enabled.store(val, Ordering::SeqCst);
            self.hooks.set_enabled(val, host.memory());
            if !val {
                host.log(
                    LogLevel::Info,
                    "viui: started disabled (config enabled = false); stock UI hooks bypassed",
                );
            }
        }

        if let Some(hot_id) = cfg.register_bool(
            "hot_reload",
            "Auto hot-reload packs",
            "Automatically reload active theme.toml and layout.toml when edited on disk.",
            true,
            Some(on_hot_reload_change),
            user,
        ) {
            self.hot_reload_enabled
                .store(cfg.get_bool(hot_id), Ordering::SeqCst);
        }

        if let Some(pause_id) = cfg.register_bool(
            "pause_dashboard",
            "PC Pause Dashboard",
            "Show the VIUI PC Pause interface when ESC Pause is open.",
            true,
            Some(on_pause_dashboard_change),
            user,
        ) {
            if let Ok(mut rt) = self.rt.lock() {
                rt.pause_dashboard.enabled = cfg.get_bool(pause_id);
                if !rt.pause_dashboard.enabled {
                    self.sync_pause_mode(&mut rt);
                }
            }
        }

        if let Some(rep_esc_id) = cfg.register_bool(
            "replace_esc_menu",
            "Replace Stock ESC Menu",
            "Completely hide the stock Pause menu and render VIUI's Full Custom PC Pause Screen instead.",
            true,
            Some(on_replace_esc_change),
            user,
        ) {
            let val = cfg.get_bool(rep_esc_id);
            if let Ok(mut rt) = self.rt.lock() {
                rt.pause_dashboard.replace_stock = val;
                self.sync_pause_mode(&mut rt);
            }
        }

        if let Some(rep_wheel_id) = cfg.register_bool(
            "replace_weapon_wheel",
            "Replace Stock Weapon Wheel (Tab)",
            "Intercept Tab so the stock weapon wheel never opens and display VIUI's Custom Radial Wheel / Hotbar with slow-mo.",
            true,
            Some(on_replace_wheel_change),
            user,
        ) {
            if let Ok(mut rt) = self.rt.lock() {
                rt.weapon_panel.replace_stock_wheel = cfg.get_bool(rep_wheel_id);
            }
        }

        if let Some(set_side_id) = cfg.register_bool(
            "left_settings_sidebar",
            "Settings Quick-Category Bar",
            "Compact non-occluding top quick-category pill bar on the Settings screen.",
            false,
            Some(on_settings_sidebar_change),
            user,
        ) {
            let val = cfg.get_bool(set_side_id);
            self.hooks.set_settings_sidebar(val, host.memory());
            if let Ok(mut rt) = self.rt.lock() {
                rt.settings_sidebar.enabled = val;
            }
        }

        if let Some(cs_id) = cfg.register_bool(
            "custom_settings",
            "Custom GPU Settings Menu",
            "Replace the native Settings screen with VIUI's GPU-rendered Settings menu (with 1-click Stock fallback).",
            true,
            Some(on_custom_settings_change),
            user,
        ) {
            let val = cfg.get_bool(cs_id);
            self.hooks.set_custom_settings_mode(val, host.memory());
            if let Ok(mut rt) = self.rt.lock() {
                rt.custom_settings.enabled = val;
            }
        }

        let id = cfg.register_bool(
            "custom_saveload",
            "Custom Save/Load UI",
            "Use the built-in Save/Load screen when the active pack has no replacement.",
            true,
            None,
            user,
        );
        if let Ok(mut rt) = self.rt.lock() {
            rt.saveload_config = id;
            self.set_custom_saveload(&mut rt, id.is_none_or(|id| cfg.get_bool(id)));
        }

        let id = cfg.register_bool(
            "custom_photo",
            "Custom Photo Studio UI",
            "Use the built-in Photo Studio when the active pack has no replacement.",
            true,
            None,
            user,
        );
        if let Ok(mut rt) = self.rt.lock() {
            rt.photo_config = id;
            self.set_custom_photo(&mut rt, id.is_none_or(|id| cfg.get_bool(id)));
        }

        if let Some(mod_hud_id) = cfg.register_bool(
            "modular_hud",
            "Modular Independent HUD Widgets",
            "Render independent movable/resizable Vitals, Wallet/Bank, and Weapon/Ammo HUD widgets (contextual Dynamic mode).",
            true,
            Some(on_modular_hud_change),
            user,
        ) {
            if let Ok(mut rt) = self.rt.lock() {
                rt.modular_hud.mode = if cfg.get_bool(mod_hud_id) {
                    HudDisplayMode::Dynamic
                } else {
                    HudDisplayMode::Off
                };
            }
        }

        if let Some(always_id) = cfg.register_bool(
            "modular_hud_always_on",
            "Modular HUD: Always Visible",
            "Keep VIUI Vitals and Money widgets permanently visible during gameplay instead of auto-hiding when idle.",
            false,
            Some(on_modular_hud_always_change),
            user,
        ) && cfg.get_bool(always_id)
            && let Ok(mut rt) = self.rt.lock()
            && rt.modular_hud.mode != HudDisplayMode::Off
        {
            rt.modular_hud.mode = HudDisplayMode::AlwaysOn;
        }

        if let Some(prompts_id) = cfg.register_bool(
            "custom_prompts_bar",
            "Custom Prompts Bar (Gameplay)",
            "Replace the vanilla bottom-right prompts bar during general gameplay (phone apps, dialogue, world prompts). Off by default so vanilla prompts stay exact.",
            false,
            Some(on_custom_prompts_change),
            user,
        ) && let Ok(mut rt) = self.rt.lock()
        {
            rt.custom_prompts_bar = cfg.get_bool(prompts_id);
        }

        if let Some(noslow_id) = cfg.register_bool(
            "wheel_no_slowmo",
            "Disable Weapon Wheel Slow-Mo & Blur",
            "Keep gameplay at 1.0x speed without blur while the weapon wheel is open (overridable by Luau packs).",
            false,
            Some(on_wheel_no_slowmo_change),
            user,
        ) && let Ok(mut rt) = self.rt.lock()
        {
            rt.wheel_slowmo_disabled = cfg.get_bool(noslow_id);
        }

        if let Some(color_id) = cfg.register_bool(
            "wheel_color_icons",
            "Weapon Wheel: Color Native Icons",
            "Request color icons in script packs. The built-in wheel keeps live artwork and uses labels for missing images when enabled.",
            false,
            Some(on_wheel_color_icons_change),
            user,
        ) && let Ok(mut rt) = self.rt.lock()
        {
            rt.wheel_color_icons = cfg.get_bool(color_id);
        }

        cfg.register_button(
            "open_editor",
            "Toggle HUD & Theme Editor",
            "Opens the live drag-and-drop HUD Layout & Theme Editor (default hotkey: Shift+F8).",
            on_btn_editor,
            user,
        );
        cfg.register_button(
            "open_vehicle_panel",
            "Toggle Vehicle Control Panel",
            "Opens the interactive mouse-clickable vehicle panel (default hotkey: Shift+F9).",
            on_btn_vehicle,
            user,
        );
        cfg.register_button(
            "open_radio_panel",
            "Toggle PC Radio Interface",
            "Opens the mouse-friendly PC radio tuner with pinned favorites (default hotkey: F10).",
            on_btn_radio,
            user,
        );
        cfg.register_button(
            "open_weapon_panel",
            "Toggle PC Weapon Hotbar",
            "Opens the PC weapon hotbar with click, scroll, and 0-9 equip (default hotkey: Shift+F10).",
            on_btn_weapon,
            user,
        );
        cfg.register_button(
            "cycle_pack",
            "Next Theme Pack",
            "Cycles to the next installed folder pack under data/viui/packs/.",
            on_btn_next_pack,
            user,
        );

        // Rebindable PengVIn Actions (zero clash with F1-F8/F10-F12/O/H/X/Tab).
        let actions = host.actions();
        let _ = actions.register_action(
            "toggle_editor", "VIUI: Toggle HUD & Theme Editor",
            "Opens or closes the live VIUI HUD Layout & Theme Editor.",
            Some(KeyChord { vk: VK_F8, modifiers: MOD_SHIFT }), true, on_action_editor, user,
        );
        let _ = actions.register_action(
            "toggle_vehicle_panel", "VIUI: Toggle Vehicle Panel",
            "Opens or closes the interactive VIUI Vehicle Control Panel.",
            Some(KeyChord { vk: VK_F9, modifiers: MOD_SHIFT }), true, on_action_vehicle, user,
        );
        let _ = actions.register_action(
            "toggle_radio_panel", "VIUI: Toggle PC Radio Interface",
            "Opens or closes the mouse-friendly PC Radio Tuner.",
            Some(KeyChord { vk: VK_F10, modifiers: 0 }), true, on_action_radio, user,
        );
        let _ = actions.register_action(
            "favorite_radio_song", "VIUI: Favorite Current Song",
            "Toggles the currently playing song in Favorites.",
            None, true, on_action_favorite_radio_song, user,
        );
        let _ = actions.register_action(
            "toggle_weapon_panel", "VIUI: Toggle PC Weapon Hotbar",
            "Opens or closes the PC Weapon Hotbar & scroll selector.",
            Some(KeyChord { vk: VK_F10, modifiers: MOD_SHIFT }), true, on_action_weapon, user,
        );

        // Subscribe to viui-sdk plugin registration bus and announce host readiness.
        if !init_plugin_bus(host.events(), user, &self.sub_handles, || {
            // Ready listeners may have registered interactive panels synchronously.
            let mut rt = self.rt.lock().unwrap_or_else(|e| e.into_inner());
            let focus = self.focus_state(&rt, self.current_input_mode(&rt));
            rt.plugins.last_focus = Some(focus);
            focus
        }) {
            host.log(LogLevel::Warn, "viui: plugin bus initialization failed");
        }

        register_console_commands(host, user);

        // Start audio last, after all fallible registrations.
        self.spectrum.start(host);
        Ok(())
    }

    pub fn tick(&self, _frame: u32, _dt: f64, player_ready: bool) {
        self.tick_inner(player_ready);
        self.hooks.apply_pause_visibility();
    }

    fn tick_inner(&self, player_ready: bool) {
        let enabled = self.enabled.load(Ordering::Relaxed);
        install_hooks_if_enabled(enabled, || self.hooks.ensure_installed(&self.host));
        if enabled {
            keypad_trace::cache_tick_runtime(&self.host);
        }
        let Ok(mut rt) = self.rt.lock() else {
            return;
        };

        if let Some(id) = rt.photo_config {
            let value = self.host.config().get_bool(id);
            if value != rt.custom_photo.enabled {
                self.set_custom_photo(&mut rt, value);
            }
        }
        if let Some(id) = rt.saveload_config {
            let value = self.host.config().get_bool(id);
            if value != rt.custom_saveload.enabled {
                self.set_custom_saveload(&mut rt, value);
            }
        }
        self.release_input(&mut rt);
        if !enabled {
            rt.keypad.tick(&self.host, false);
            rt.interrupt_settings(&self.host);
            rt.custom_settings.end_session();
            rt.custom_pengvin.end_session();
            rt.pending_keys = PendingKeys::default();
            rt.pending_pause = None;
            rt.pending_wheel_activate = None;
            rt.pending_qs_activation = None;
            rt.pending_qs_focus_slot = None;
            rt.pending_wheel = None;
            rt.reset_photo();
            rt.alert = AlertModalSnapshot::default();
            rt.pending_alert_respond = None;
            rt.alert_respond_deadline = None;
            rt.alert_unresponsive_handle = None;
            rt.pending_help_select = None;
            rt.pending_saveload = None;
            rt.custom_saveload.clear_confirm();
            rt.saveload_esc_held = false;
            rt.saveload = SaveLoadSnapshot::default();
            rt.drawer = PauseDrawer::default();
            rt.clear_game_capture();
            rt.settings_option_cache.clear();
            self.hooks.set_enabled(false, self.host.memory());
            self.hooks.set_quick_select_owner(QuickSelectOwner::Native);
            rt.vehicle_input.cancel("menu_closed");
            rt.vehicle_menu = None;
            self.hooks.set_hide_stock_prompts_bar(false);
            rt.quick_select = QuickSelectSnapshot::default();
            rt.editor.close();
            rt.vehicle_panel.close();
            rt.radio_panel.close();
            rt.weapon_panel.close();
            rt.game_state.reset_slowmo(self.host.natives());
            rt.game_state.unfreeze_radio_on_shutdown(self.host.natives());
            rt.input.release_all(self.host.input());
            rt.plugins.keep_cursor_visible = false;
            self.publish_state(rt, InputMode::HudPassive);
            return;
        }

        let mem = self.host.memory();
        let previous = std::mem::replace(&mut rt.alert, self.hooks.poll_alert_snapshot(mem));
        if !rt.alert.can_render() || !previous.active || !rt.alert.same_buttons(&previous) {
            rt.pending_alert_respond = None;
            rt.alert_respond_deadline = None;
            rt.alert_unresponsive_handle = None;
            self.hooks.set_alert_custom_mode(false);
        }
        if let Some((handle, confirm)) = rt.pending_alert_respond.take()
            && !rt.editor.open
            && rt.alert_respond_deadline.is_none()
            && rt.alert_unresponsive_handle != Some(handle)
            && rt.alert.active
            && rt.alert.handle == handle
            && rt.alert.can_respond(confirm)
        {
            let sent = self.hooks.respond_alert(mem, &rt.alert, confirm);
            rt.alert = self.hooks.poll_alert_snapshot(mem);
            if !rt.alert.can_render() || !rt.alert.same_buttons(&previous) {
                rt.alert_respond_deadline = None;
                rt.alert_unresponsive_handle = None;
                self.hooks.set_alert_custom_mode(false);
            } else if !sent {
                rt.alert_unresponsive_handle = Some(handle);
                self.hooks.set_alert_custom_mode(false);
            } else {
                rt.alert_respond_deadline
                    .get_or_insert_with(|| Instant::now() + Duration::from_millis(600));
            }
        }
        if rt.alert.active
            && rt
                .alert_respond_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            let handle = rt.alert.handle;
            rt.alert_unresponsive_handle = Some(handle);
            rt.alert_respond_deadline = None;
            rt.pending_alert_respond = None;
            self.hooks.set_alert_custom_mode(false);
            self.host.log(
                LogLevel::Warn,
                &format!("viui: alert handle {handle:?} did not dismiss; falling back to native input"),
            );
        }
        if rt.alert.active {
            rt.pending_pause = None;
            rt.pending_wheel_activate = None;
            rt.pending_qs_activation = None;
            rt.pending_help_select = None;
            rt.pending_saveload = None;
            if rt.alert.is_photo_exit() && self.hooks.is_photo_page_active() {
                self.hooks.set_photo_custom_mode(true);
            }
            rt.reset_photo();
            rt.interrupt_settings(&self.host);
        }
        if rt.pending_replace_esc_sync {
            self.sync_pause_mode(&mut rt);
        }
        self.reconcile_pause_drawer(&mut rt);
        transitions::refresh(&self.host, player_ready && !rt.editor.open
            && (!self.hooks.is_pause_root_active() || rt.pause_dashboard.enabled));

        // Intercept deep-bound `Tab` while playing so the stock weapon wheel never pops up behind
        // ours — EXCEPT when a non-trunk world interaction prompt OR native radial wheel is active!
        // Vehicle trunk / loadout prompts stay routed to VIUI's custom wheel in Trunk Loadout mode.
        let pause_root = self.hooks.is_pause_root_active();
        let custom_root = pause_root && rt.pause_dashboard.enabled && rt.pause_dashboard.replace_stock
            && !rt.editor.open && !rt.alert.active;
        if custom_root {
            let entering = rt.pause_generation != transitions::generation();
            let RuntimeState { radio_panel, vehicle_panel, weapon_panel, .. } = &mut *rt;
            prepare_pause_root(entering, radio_panel, vehicle_panel, weapon_panel);
        }
        if let Some((cat, ord)) = rt.pending_help_select.take() {
            if let Err(err) = self.hooks.help_select(self.host.memory(), cat, ord) {
                self.host.log(LogLevel::Warn, &format!("viui: {err}"));
            }
        }
        self.hooks.refresh_help_snapshot(self.host.memory());
        if !self.hooks.is_saveload_page_active() {
            rt.custom_saveload.clear_confirm();
            rt.saveload_esc_held = false;
            rt.saveload = SaveLoadSnapshot::default();
            rt.pending_saveload = None;
        } else {
            if rt.alert.active || self.hooks.saveload_covered() || rt.editor.open {
                rt.custom_saveload.clear_confirm();
                rt.pending_saveload = None;
            }
            if let Some(action) = rt.pending_saveload.take()
                && self.hooks.saveload_current(&rt.saveload)
                && self.hooks.is_saveload_custom()
            {
                let mem = self.host.memory();
                let result = match action {
                    SaveLoadExecRequest::Select(idx) => self.hooks.saveload_select(mem, idx),
                    SaveLoadExecRequest::ConfirmPrimary(slot) => {
                        transitions::cancel();
                        self.hooks.saveload_action(mem, slot, false)
                    }
                    SaveLoadExecRequest::DeleteConfirmed(slot) => self.hooks.saveload_action(mem, slot, true),
                };
                if let Err(err) = result {
                    self.host.log(LogLevel::Warn, &format!("viui: {err}"));
                }
            }
            self.hooks.tick_saveload_refresh(self.host.memory());
            rt.saveload = self.hooks.saveload_snapshot(self.host.memory());
        }
        if !self.hooks.is_photo_page_active() || rt.alert.active || rt.editor.open {
            rt.reset_photo();
        } else {
            for (tab, action) in std::mem::take(&mut rt.photo_actions) {
                let photo = self.hooks.photo_telemetry(mem);
                if !photo.active || photo.ui_hidden || tab != photo.active_tab || self.hooks.photo_controls_blocked() {
                    rt.photo_slider_drive = None;
                    break;
                }
                self.dispatch_photo(&mut rt, &photo, action);
            }
            self.tick_photo_slider(&mut rt);
        }
        let any_pause = self.hooks.is_any_pause_menu_open();
        // The overlay shares this lock. Do not scan gameplay prompts or the full
        // ActionTable on the critical path between confirmed ownership and drawing.
        let (effective_trunk_prompt, passthrough_prompt, native_wheel, _prompts) = if custom_root {
            Default::default()
        } else {
            self.eval_tab_prompt_state(&rt)
        };
        rt.game_state.set_trunk_prompt_active(effective_trunk_prompt);
        if native_wheel || (passthrough_prompt && !rt.weapon_panel.tab_held) {
            rt.tab_passthrough_held = true;
            rt.tab_passthrough_until = Instant::now() + Duration::from_millis(350);
        } else if !native_wheel
            && !passthrough_prompt
            && Instant::now() >= rt.tab_passthrough_until
            && !self.host.input().is_key_down(VK_TAB)
        {
            rt.tab_passthrough_held = false;
        }
        let activity_reason = if custom_root {
            rt.activity_hud_reason
        } else if player_ready {
            self.hooks.active_activity_reason(self.host.memory())
        } else {
            None
        };
        let activity_suspend = activity_reason.is_some();
        rt.activity_hud_reason = activity_reason;
        rt.activity_hud_suspended = activity_suspend;
        let effective_modular_hud = rt.modular_hud.is_active() && !activity_suspend;

        // The hook observes original alpha even while our overlay hides the bars.
        let native_vitals_vis = (!effective_modular_hud && !activity_suspend)
            .then(|| self.hooks.native_vitals_recently_visible(1200));
        let native_top_right_vis = self.hooks.native_top_right_recently_visible(1200);
        let fast_radio_poll = rt.radio_panel.open || rt.vehicle_menu.is_some();
        rt.game_state.tick(
            self.host.natives(),
            self.host.memory(),
            player_ready,
            native_vitals_vis,
            native_top_right_vis,
            fast_radio_poll,
            any_pause,
        );
        // Use the live page even when closing leaves a populated, visible tree behind.
        let in_vehicle = rt.game_state.vehicle.in_vehicle;
        let raw_qs_page = self.hooks.read_quick_select_header(mem);
        if raw_qs_page.is_some() {
            transitions::cancel_close();
        }
        if in_vehicle && rt.radio_panel.open && rt.replace_stock_vehicle_menu
            && matches!(raw_qs_page, Some(vehicle_menu::MAIN_PAGE | vehicle_menu::EPISODES_PAGE))
        {
            rt.radio_panel.close();
            rt.input.clear_edges();
            rt.pending_keys = PendingKeys::default();
        }
        if rt.weapon_panel.open && matches!(raw_qs_page, Some(vehicle_menu::MAIN_PAGE | vehicle_menu::EPISODES_PAGE)) {
            rt.weapon_panel.close();
            rt.quick_select.open = false;
            rt.pending_wheel_activate = None;
            rt.pending_qs_activation = None;
            rt.pending_qs_focus_slot = None;
            rt.pending_wheel = None;
        }
        let page = (player_ready && !custom_root && rt.quick_select_allowed(&self.hooks))
            .then_some(raw_qs_page)
            .flatten();
        if !matches!(page, Some(vehicle_menu::MAIN_PAGE | vehicle_menu::EPISODES_PAGE)) {
            rt.vehicle_released = false;
        }
        // Assert suppression as soon as a custom-owned HUD_QUICK_SELECT page is detected,
        // including closing frames after X release, so vanilla never flashes in between.
        let wanted = QuickSelectOwner::classify(
            page,
            in_vehicle,
            rt.weapon_panel.replace_stock_wheel && rt.weapon_panel.style() == WeaponStyle::RadialWheel,
            rt.replace_stock_vehicle_menu,
        );
        if wanted != QuickSelectOwner::Native {
            let now = Instant::now();
            rt.qs_closing = Some((
                wanted,
                now + Duration::from_millis(650),
                now + Duration::from_millis(1800),
            ));
            self.hooks.set_quick_select_owner_preserving_anchors(wanted);
        }
        let mut menu = if wanted == QuickSelectOwner::Vehicle && !rt.vehicle_released {
            self.hooks
                .read_vehicle_menu_snapshot(mem, rt.vehicle_menu_generation)
                .filter(|m| Some(m.page_hash) == page)
        } else {
            None
        };
        if let Some(next) = &mut menu
            && rt.vehicle_menu.as_ref().is_none_or(|old| !next.same_scene(old))
        {
            rt.vehicle_menu_generation = rt.vehicle_menu_generation.wrapping_add(1);
            next.generation = rt.vehicle_menu_generation;
            if rt.vehicle_menu.is_some() { rt.input.clear_edges(); }
            self.hooks.clear_quick_select_anchors(QuickSelectOwner::Vehicle);
        }
        if menu.is_none() && rt.vehicle_menu.is_some() { rt.input.clear_edges(); }
        if let Some(m) = &menu
            && !any_pause && !rt.editor.open && !rt.alert.active
        {
            let RuntimeState { vehicle_input, game_state, .. } = &mut *rt;
            if let Some(cmd) = vehicle_input.dispatch_vehicle_action(m, &game_state.radio, |click, trace| {
                self.hooks.vehicle_event(mem, m, click, trace)
            }) {
                game_state.queue_radio_cmd(cmd);
            }
        } else {
            rt.vehicle_input.cancel("menu_inactive");
        }
        rt.vehicle_menu = menu;
        {
            let RuntimeState { radio_logos, svg_atlas, game_state, vehicle_menu, .. } = &mut *rt;
            let active = vehicle_menu
                .as_ref()
                .filter(|m| {
                    self.hooks.quick_select_owner() == QuickSelectOwner::Vehicle
                        && self.hooks.has_visible_vehicle_center_anchor(m)
                });
            radio_logos.tick(&self.host, active, &game_state.radio, svg_atlas);
        }
        if wanted == QuickSelectOwner::Weapon {
            let mut wheel = self.hooks.read_quick_select(mem);
            if wheel_changed(&rt.quick_select, &wheel) {
                self.hooks.clear_quick_select_anchors(QuickSelectOwner::Weapon);
                rt.wheel_generation = rt.wheel_generation.wrapping_add(1);
                rt.pending_wheel_activate = None;
                rt.pending_qs_activation = None;
                rt.pending_qs_focus_slot = None;
                rt.pending_wheel = None;
            }
            // A new native focus on a third card supersedes the pending click.
            if let Some(pending) = rt.pending_wheel_activate
                && let Some(index) = wheel.selected_slot
                && index != pending.target.index
                && Some(index) != rt.quick_select.selected_slot
            {
                rt.pending_wheel_activate = None;
            }
            enrich_quick_select_slots(&mut wheel, &rt.quick_select, &rt.game_state.weapons);
            rt.quick_select = wheel;
            if rt.quick_select.open {
                let rs = &mut *rt;
                let blocked = any_pause || rs.editor.open || rs.alert.active;
                if blocked || rs.pending_wheel.is_some() || rs.pending_qs_focus_slot.is_some()
                    || rs.pending_qs_activation.is_some()
                {
                    rs.pending_wheel_activate = None;
                }
                if let Some(target) = tick_pending_wheel_activate(&mut rs.pending_wheel_activate, &rs.quick_select) {
                    self.hooks.activate_or_focus_wheel_item(mem, target);
                }
                let mut action = rs.pending_wheel.take()
                    .filter(|(generation, _)| *generation == rs.wheel_generation)
                    .map(|(_, action)| action);
                if let Some(req) = rs.pending_qs_activation.take() {
                    let target = req.action.target;
                    let valid = if rs.quick_select.selected_slot == Some(target.index) {
                        req.confirmed(rs.wheel_generation, &rs.quick_select)
                    } else {
                        req.current(rs.wheel_generation) && rs.quick_select.target(target.index) == Some(target)
                    };
                    if valid {
                        action = Some(QuickSelectAction::ActivateItem(target));
                    }
                }
                let focus = rs.pending_qs_focus_slot.take();
                if !blocked {
                    match action {
                        Some(QuickSelectAction::ActivateItem(target)) => {
                            if self.hooks.activate_or_focus_wheel_item(mem, target)
                                == fwui_hooks::WheelActivateResult::FocusPending
                            {
                                rs.pending_wheel_activate = Some(PendingWheelActivate { target, frames_left: 12 });
                            }
                        }
                        Some(other) => { self.hooks.wheel_event(mem, other); }
                        None => {
                            if let Some(idx) = focus
                                && (1..=rs.quick_select.slots.len()).contains(&idx)
                            {
                                self.hooks.focus_quick_select_slot(mem, rs.quick_select.slots[idx - 1].node_ptr);
                            }
                        }
                    }
                }
            } else {
                rt.pending_qs_focus_slot = None;
                rt.pending_wheel_activate = None;
                rt.pending_qs_activation = None;
                rt.pending_wheel = None;
            }
        } else {
            rt.pending_wheel = None;
            rt.quick_select = QuickSelectSnapshot::default();
            rt.pending_qs_focus_slot = None;
            rt.pending_wheel_activate = None;
            rt.pending_qs_activation = None;
        }

        // Release only when HUD_QUICK_SELECT is genuinely gone or replacement is disabled.
        let suppress_closing_under_radio = rt.radio_panel.open
            && rt.replace_stock_vehicle_menu
            && matches!(raw_qs_page, Some(vehicle_menu::MAIN_PAGE | vehicle_menu::EPISODES_PAGE));
        if wanted == QuickSelectOwner::Native {
            if suppress_closing_under_radio {
                self.hooks.clear_quick_select_anchors(QuickSelectOwner::Vehicle);
            } else if let Some((closing_owner, min_until, max_until)) = rt.qs_closing
                && should_hold_qs_closing(
                    raw_qs_page,
                    closing_owner,
                    rt.quick_select_replacement_enabled(closing_owner),
                    Instant::now(),
                    min_until,
                    max_until,
                    self.hooks.quick_select_children_recently_visible(150),
                )
            {
                // Keep HUD_QUICK_SELECT suppressed with empty anchors until its exit animation finishes.
                self.hooks.clear_quick_select_anchors(closing_owner);
            } else {
                rt.qs_closing = None;
                self.hooks.set_quick_select_owner(QuickSelectOwner::Native);
            }
        }
        let owner = if wanted != QuickSelectOwner::Native {
            wanted
        } else {
            rt.quick_select_candidate(page)
        };
        let want_custom_prompts = player_ready
            && !pause_root
            && !any_pause
            && !self.hooks.is_map_open()
            && !transitions::curtain_active()
            && !self.hooks.is_settings_open()
            && !activity_suspend
            && ((rt.custom_prompts_bar && effective_modular_hud)
                || owner != QuickSelectOwner::Native);
        self.hooks.set_hide_stock_prompts_bar(want_custom_prompts);
        if want_custom_prompts {
            rt.prompts_bar = self.hooks.read_prompts_bar(self.host.memory());
        } else {
            rt.prompts_bar.entries.clear();
        }

        if player_ready
            && rt.weapon_panel.replace_stock_wheel
            && rt.weapon_panel.style() == WeaponStyle::Hotbar
            && !in_vehicle
            && !any_pause
            && !rt.editor.open
            && !passthrough_prompt
            && !native_wheel
            && !rt.tab_passthrough_held
        {
            self.host.input().block_key(VK_TAB);
        }

        // Periodically scan `fwuiManager` scenes for `fwuiMinimap` until found, and re-dirty
        // once per second if a modified minimap transform hasn't been dispatched yet (e.g. after
        // waking from idle camera).
        if player_ready && !any_pause && rt.last_minimap_scan.elapsed() >= Duration::from_secs(1) {
            let need_discover = !self.hooks.has_minimap_node();
            let minimap_modified = rt
                .packs
                .active_pack()
                .layout
                .find("minimap")
                .is_some_and(|e| e.is_modified());
            let need_redirty =
                !need_discover && minimap_modified && self.hooks.stats().map_vp_modified == 0;
            if need_discover || need_redirty {
                rt.last_minimap_scan = Instant::now();
                if need_discover {
                    if self.hooks.discover_minimap_node(self.host.memory()) {
                        self.hooks.dirty_all(self.host.memory());
                    }
                } else {
                    self.hooks.dirty_all(self.host.memory());
                }
            }
        }

        let game_active = self.hooks.is_game_interactive();
        self.tick_pause(&mut rt, self.hooks.is_pause_root_active(), game_active);
        if custom_root && !rt.live_pause_rows.is_empty() {
            transitions::first_snapshot(rt.pause_generation);
        }
        self.sync_text(&mut rt);
        self.tick_settings(&mut rt);
        rt.settings_input.unblocking = false;

        if rt.pending_settings_sidebar_sync {
            rt.pending_settings_sidebar_sync = false;
            self.hooks
                .set_settings_sidebar(rt.settings_sidebar.enabled, self.host.memory());
        }
        if rt.pending_custom_settings_sync {
            rt.pending_custom_settings_sync = false;
            self.hooks
                .set_custom_settings_mode(rt.custom_settings.enabled, self.host.memory());
        }
        if rt.pending_custom_pengvin_sync {
            rt.pending_custom_pengvin_sync = false;
            self.hooks
                .set_pengvin_custom_mode(rt.custom_pengvin.enabled, self.host.memory());
        }

        // Keep HUD quadrant visibility in sync on the tick thread.
        self.hooks
            .sync_modular_hud_visibility(self.host.memory(), effective_modular_hud);

        let mut pending_settings_refresh: Option<(u64, usize, custom_settings::SettingsOptionCache)> = None;
        if self.hooks.is_settings_open() {
            let generation = fwui_hooks::settings_list_generation();
            let tabs_empty = if self.hooks.settings_is_pengvin() {
                rt.custom_pengvin.snapshot.tabs.is_empty()
            } else {
                rt.custom_settings.snapshot.tabs.is_empty()
            };
            if !rt.validate_active_settings(&self.hooks, generation)
                || tabs_empty
                || rt.last_settings_poll.elapsed() >= Duration::from_millis(150)
            {
                rt.last_settings_poll = Instant::now();
                let vm = self.hooks.settings_vm_ptr();
                let cache = std::mem::take(&mut rt.settings_option_cache);
                pending_settings_refresh = Some((generation, vm, cache));
            }
            self.hooks.apply_settings_visibility(self.host.memory());
        } else if rt.custom_settings.snapshot.vm_ptr != 0 || rt.custom_pengvin.snapshot.vm_ptr != 0
            || rt.settings_option_cache.generation().is_some()
        {
            rt.validate_settings(None);
            rt.custom_settings.end_session();
            rt.custom_pengvin.end_session();
            fwui_hooks::clear_ui_converter_cache();
            self.hooks.set_settings_is_pengvin(false);
        }

        if let Some((generation, vm, mut cache)) = pending_settings_refresh {
            drop(rt);
            // Perform heavy fwuiManager / SettingsVM / CText reads without holding `rt`.
            let live_vals = self.hooks.read_settings_live_row_values(mem);
            let snapshot = snapshot_settings_vm_with_labels(mem, vm, &live_vals, &mut cache);
            let valid = snapshot.is_some() && vm == self.hooks.settings_vm_ptr()
                && self.hooks.is_settings_open() && generation == fwui_hooks::settings_list_generation();
            let Ok(locked) = self.rt.lock() else {
                return;
            };
            rt = locked;
            if valid && let Some(snap) = snapshot {
                rt.settings_option_cache = cache;
                if rt.validate_settings(Some(generation)) {
                    self.hooks.set_settings_is_pengvin(snap.is_pengvin);
                    if snap.is_pengvin {
                        rt.custom_pengvin.refresh(snap, fwui_hooks::settings_page_generation());
                        if rt.custom_settings.snapshot.vm_ptr != 0 {
                            rt.custom_settings.clear_snapshot();
                        }
                    } else {
                        rt.custom_settings.refresh(snap, fwui_hooks::settings_page_generation());
                        if rt.custom_pengvin.snapshot.vm_ptr != 0 {
                            rt.custom_pengvin.clear_snapshot();
                        }
                    }
                }
            } else {
                rt.validate_settings(None);
            }
        }

        if self.hot_reload_enabled.load(Ordering::Relaxed) && rt.packs.poll_hot_reload() {
            rt.pending_pack_sync = true;
            rt.pending_theme_broadcast = true;
            let name = rt.packs.active_pack().manifest.name.clone();
            self.host.log(
                LogLevel::Info,
                &format!("viui: hot-reloaded pack '{name}' from disk"),
            );
            self.host.toast(&format!("VIUI Hot-Reload: {name}"), 1800);
        }

        let theme_event = if rt.pending_pack_sync { self.sync_hooks(&mut rt) } else { None };

        if !any_pause && !self.hooks.is_map_open()
            && rt.game_state.hud.ready && rt.game_state.hud.gameplay_active
        {
            self.hooks.refresh_minimap_alpha(mem);
        }
        if rt.game_state.weapons.ready {
            let unarmed = rt
                .game_state
                .weapons
                .weapons
                .iter()
                .find(|w| w.is_unarmed)
                .map(|w| w.hash)
                .unwrap_or(state::WEAPON_UNARMED);
            let cur = rt.game_state.weapons.current_hash;
            rt.weapon_panel.observe_current_weapon(cur, unarmed);
        }

        // Configurable slow-motion & blur for Custom Weapon Wheel / Luau packs.
        let fx = rt.luau.wheel_fx();
        let wheel_fx_armed = (owner == QuickSelectOwner::Weapon
            || rt.weapon_panel.is_visibly_open()
            || (owner == QuickSelectOwner::Native
                && rt.weapon_panel.style() == WeaponStyle::RadialWheel
                && rt.quick_select_allowed(&self.hooks)))
            && player_ready
            && !pause_root
            && !rt.editor.open
            && rt.weapon_panel.replace_stock_wheel;
        let suppress_blur = rt.wheel_slowmo_disabled || fx.blur == Some(false);
        let suppress_audio_fx =
            rt.wheel_slowmo_disabled || fx.time_scale.is_some_and(|s| s >= 0.99);
        self.hooks
            .set_wheel_suppress_blur(wheel_fx_armed && suppress_blur);
        self.hooks
            .set_wheel_suppress_native_fx(wheel_fx_armed && suppress_audio_fx);
        let wheel_open_now = player_ready
            && !pause_root
            && !rt.editor.open
            && (rt.weapon_panel.is_visibly_open() || rt.quick_select.open);
        if rt.quick_select.open && !pause_root && !rt.editor.open {
            let desired_wheel_scale = if rt.wheel_slowmo_disabled {
                Some(1.0)
            } else {
                fx.time_scale
            };
            if let Some(scale) = desired_wheel_scale {
                self.hooks
                    .set_wheel_script_timescale_lock(self.host.memory(), scale >= 0.99);
                self.hooks
                    .override_wheel_timescale(self.host.memory(), scale);
                rt.wheel_timescale_overridden = true;
            } else {
                self.hooks
                    .set_wheel_script_timescale_lock(self.host.memory(), false);
            }
        } else {
            self.hooks
                .set_wheel_script_timescale_lock(self.host.memory(), false);
            if rt.wheel_timescale_overridden {
                self.hooks
                    .override_wheel_timescale(self.host.memory(), 1.0);
                rt.wheel_timescale_overridden = false;
            }
        }

        let target_scale = if !wheel_open_now {
            None
        } else if rt.weapon_panel.is_visibly_open() {
            if rt.wheel_slowmo_disabled {
                None
            } else {
                fx.time_scale.or(Some(0.25))
            }
        } else {
            None
        };
        rt.game_state.sync_slowmo(self.host.natives(), target_scale);

        let pause_dock_vis = pause_root
            && rt.pause_dashboard.enabled
            && !rt.pause_dashboard.replace_stock
            && !rt.editor.open
            && !rt.radio_panel.open
            && !rt.vehicle_panel.open
            && !rt.weapon_panel.open;
        let settings_pill_vis = !rt.custom_settings.enabled
            && self.hooks.is_settings_open()
            && !self.hooks.settings_is_pengvin();
        let pengvin_pill_vis = self.host.capabilities().pengvin_settings && !rt.custom_pengvin.enabled
            && self.hooks.is_settings_open()
            && self.hooks.settings_is_pengvin()
            && !self.hooks.is_settings_modal_open();
        let help_pill_vis = self.hooks.is_help_page_active()
            && !rt.luau.has_help_hook()
            && !rt.custom_help.enabled
            && !rt.editor.open;
        let settings_vis = rt.settings_sidebar.enabled && self.hooks.is_settings_open();
        let game_interactive = game_active && rt.luau.game_capture_zone.is_some();
        let saveload_pill_vis = self.hooks.is_saveload_page_active()
            && !self.hooks.saveload_covered() && !rt.luau.has_saveload_hook()
            && !rt.custom_saveload.enabled && !rt.editor.open;
        let any_passive_ui = if rt.alert.active {
            rt.alert_pill_visible()
        } else if self.hooks.is_photo_page_active() {
            !rt.editor.open && rt.photo_zone.is_some()
        } else {
            pause_dock_vis
                || saveload_pill_vis
                || help_pill_vis
                || settings_pill_vis
                || pengvin_pill_vis
                || settings_vis
                || game_interactive
        };
        rt.plugins.keep_cursor_visible = any_passive_ui;
        if !any_passive_ui {
            rt.input.set_passive_capture_zone(None);
        }
        self.sync_text(&mut rt);
        let mode = self.current_input_mode(&rt);
        rt.input
            .sync_arbitration(self.host.input(), mode, any_passive_ui);
        let free = self.keypad_free(&rt);
        rt.keypad.tick(&self.host, free);
        // Host listeners can synchronously re-enter the mod.
        self.publish_state(rt, mode);
        if let Some(payload) = theme_event {
            self.emit_plugin_event(TOPIC_THEME_CHANGED, &payload);
        }
    }

    pub fn overlay(&self, surface: &Overlay) {
        self.hooks.apply_pause_visibility();
        self.overlay_inner(surface);
        // Includes idle, alert and photo returns, and curtain settlement during draw.
        self.hooks.apply_pause_visibility();
    }

    fn overlay_inner(&self, surface: &Overlay) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let enter_ms = transitions::now_ms();
        let Ok(mut rt) = self.rt.lock() else {
            return;
        };
        self.sync_text(&mut rt);
        rt.luau.drain_canvases(surface);
        // Drain before any idle/alert/photo early return. A page switch cannot replay a key.
        let mut keys = std::mem::take(&mut rt.pending_keys);
        if rt.editor.open { keys = PendingKeys::default(); }
        let menu_generation = transitions::generation();
        rt.last_custom_renderer = None;
        if self.hooks.is_pause_root_active() {
            transitions::first_overlay_at(menu_generation, enter_ms);
            transitions::first_overlay_lock(menu_generation);
        }
        if rt.pause_generation != menu_generation {
            rt.live_pause_rows.clear();
            rt.pause_dashboard.activity = PauseActivitySnapshot::default();
        }
        rt.last_surface_size = (surface.width, surface.height);

        // Update status counts and release stale textures even with no visible panels.
        let RuntimeState { packs, svg_atlas, prewarm, fonts, .. } = &mut *rt;
        fonts.begin_frame();
        let pack = packs.active_pack();
        let asset_generation = packs.generation();
        svg_atlas.sync_pack(
            surface,
            &pack.dir,
            asset_generation,
            pack.theme.icon_atlas_file.as_deref(),
            pack.theme.radio_logo_atlas.as_deref(),
        );
        let changed = prewarm.sync(surface, &pack.manifest.id, asset_generation, &pack.dir, svg_atlas);
        if changed {
            fonts.reset_pack(surface, pack.font_bytes.as_deref());
        }

        let alert_active = rt.alert.active;
        let pause_open = self.hooks.is_pause_root_active();
        let saveload_active = self.hooks.is_saveload_page_active();
        let help_active = self.hooks.is_help_page_active();
        let photo_active = self.hooks.is_photo_page_active();
        let game_active = self.hooks.is_game_interactive();
        let render_game = game_active && rt.pause_dashboard.enabled && rt.pause_dashboard.replace_stock
            && !rt.editor.open && !alert_active;
        if !render_game {
            rt.clear_game_capture();
            self.hooks.set_game_custom_mode(false);
        }
        let submenu_active =
            alert_active || game_active || saveload_active || help_active || photo_active;
        let pause_vis = !submenu_active && (pause_open || !self.hooks.is_any_pause_menu_open())
            && rt.pause_dashboard.is_visible(pause_open);
        let settings_open = self.hooks.is_settings_open();
        let settings_is_pengvin = self.hooks.settings_is_pengvin();
        let settings_modal_open = self.hooks.is_settings_modal_open();
        let custom_settings_vis =
            rt.custom_settings.enabled && settings_open && !settings_is_pengvin && !settings_modal_open;
        let settings_pill_vis =
            !rt.settings_sidebar.enabled && !rt.custom_settings.enabled && settings_open && !settings_is_pengvin && !settings_modal_open;
        let custom_pengvin_vis =
            settings_open && settings_is_pengvin && !settings_modal_open
                && rt.custom_pengvin.enabled;
        let pengvin_pill_vis = self.host.capabilities().pengvin_settings
            && !rt.settings_sidebar.enabled && !rt.custom_pengvin.enabled
                && settings_open && settings_is_pengvin && !settings_modal_open;
        let help_pill_vis =
            help_active && !alert_active && !rt.luau.has_help_hook()
                && !rt.custom_help.enabled && !rt.editor.open;
        let settings_vis = rt.settings_sidebar.enabled && settings_open && !settings_modal_open;
        let weapon_vis = rt.weapon_panel.is_visibly_open();
        let raw_qs_header = if rt.quick_select.open || rt.vehicle_menu.is_some() {
            self.hooks.read_quick_select_header(self.host.memory())
        } else {
            None
        };
        let owner = if (rt.quick_select.open || rt.vehicle_menu.is_some())
            && rt.quick_select_allowed(&self.hooks)
            && surface.width > 0.
            && surface.height > 0.
        {
            rt.quick_select_candidate(raw_qs_header)
        } else {
            QuickSelectOwner::Native
        };
        if owner == QuickSelectOwner::Native && (rt.quick_select.open || rt.vehicle_menu.is_some()) {
            if raw_qs_header.is_none()
                && let Some((closing_owner, _, _)) = rt.qs_closing
                && rt.quick_select_replacement_enabled(closing_owner)
            {
                self.hooks.clear_quick_select_anchors(closing_owner);
            } else {
                rt.qs_closing = None;
                self.hooks.set_quick_select_owner(owner);
            }
            if rt.vehicle_menu.is_some() { rt.input.clear_edges(); }
            rt.vehicle_input.cancel("menu_closed");
            rt.vehicle_menu = None;
        }
        let quick_select_vis = owner != QuickSelectOwner::Native;
        let native_wheel_vis = !pause_open && self.hooks.is_native_wheel_active(self.host.memory());
        let map_open = self.hooks.is_map_open();
        let curtain_active = transitions::curtain_active()
            && !alert_active
            && !rt.editor.open
            && !map_open;
        let any_menu_open = self.hooks.is_any_pause_menu_open() || map_open || curtain_active;
        let hud_allowed = !rt.activity_hud_suspended
            && !pause_open
            && !submenu_active
            && !settings_open
            && !any_menu_open;
        let weapon_panel_vis = weapon_vis || quick_select_vis || native_wheel_vis;
        // Run before the no-visible-panels return, including in stock HUD mode.
        if !changed && !any_menu_open && !submenu_active && !pause_open && !pause_vis
            && !settings_open && !settings_modal_open && !weapon_panel_vis
            && !rt.editor.open && !rt.radio_panel.open && !rt.vehicle_panel.open
        {
            let RuntimeState { prewarm, fonts, svg_atlas, luau, .. } = &mut *rt;
            prewarm.step(surface, fonts, svg_atlas, luau);
        }
        let gameplay = rt.game_state.hud.ready && rt.game_state.hud.gameplay_active;
        let hud_vis = rt.modular_hud.is_active()
            && hud_allowed
            && ((!weapon_panel_vis && gameplay) || rt.editor.open);
        rt.last_hud_vis = hud_vis;
        // Re-sample live menu/curtain state independently to catch late attach/race frames.
        if hud_vis
            && !rt.editor.open
            && (self.hooks.is_any_pause_menu_open()
                || self.hooks.is_map_open()
                || transitions::curtain_active())
        {
            rt.hud_bleed_during_menu_count = rt.hud_bleed_during_menu_count.saturating_add(1);
        }
        // A newly selected script can provide the only visible overlay in Stock HUD mode.
        let pack = rt.packs.active_pack();
        let needs_pack_load = rt.luau.needs_load(&pack.manifest.id, rt.packs.generation());
        let needs_script = pack.script_source.is_some() && needs_pack_load;
        let saveload_fallback = saveload_active && !alert_active && !rt.luau.has_saveload_hook()
            && !self.hooks.saveload_covered() && !rt.editor.open;
        let saveload_builtin_vis = saveload_fallback && rt.custom_saveload.enabled;
        let saveload_pill_vis = saveload_fallback && !rt.custom_saveload.enabled;
        let wants_submenu = (submenu_active && needs_script)
            || render_game
            || saveload_builtin_vis || saveload_pill_vis
            || (saveload_active && rt.luau.has_saveload_hook())
            || (help_active && !alert_active)
            || photo_active
            || alert_active;
        let wants_map = pack.theme.minimap_frame.style.is_enabled()
            || rt.luau.has_minimap_hook()
            || needs_script;
        let show_minimap_view = wants_map
            && hud_allowed
            && !pause_vis
            && !weapon_panel_vis
            && !rt.radio_panel.open
            && !rt.vehicle_panel.open
            && (rt.editor.open || gameplay);
        // Share one target sample across the editor, minimap frame, and dynamic vitals placement.
        let live_minimap = if rt.editor.open || show_minimap_view || hud_vis {
            self.hooks.live_minimap_rect(1200)
        } else {
            None
        };
        let minimap = if show_minimap_view {
            minimap_view(
                &pack.layout,
                live_minimap,
                rt.editor.open,
                surface.width,
                surface.height,
            )
        } else {
            None
        };
        let prompts_vis =
            (!rt.prompts_bar.entries.is_empty() && (quick_select_vis || hud_vis)) || rt.editor.open;
        let any_plugin_visible = rt.plugins.panels.iter().any(|p| p.visible);

        let other_visible = rt.editor.open || rt.vehicle_panel.open || rt.radio_panel.open
            || weapon_vis || quick_select_vis || pause_vis || wants_submenu || needs_pack_load
            || custom_settings_vis || settings_pill_vis || settings_vis || hud_vis
            || curtain_active || minimap.is_some() || prompts_vis || any_plugin_visible;
        let keypad_hint_vis = keypad_hint_visible(
            rt.keypad.is_active(),
            rt.editor.open,
            pause_open,
            game_active,
            alert_active,
            rt.radio_panel.open,
            rt.weapon_panel.open,
            rt.vehicle_panel.open,
        );
        if overlay_idle(other_visible, custom_pengvin_vis, pengvin_pill_vis, keypad_hint_vis) {
            self.hooks.set_alert_custom_mode(false);
            rt.pending_alert_respond = None;
            self.hooks.set_help_custom_mode(false);
            self.hooks.set_saveload_custom_mode(false);
            self.hooks.set_photo_custom_mode(false);
            rt.reset_photo();
            rt.input.set_passive_capture_zone(None);
            rt.pending_saveload = None;
            return;
        }

        // Compute per-frame timing for smooth Luau animations.
        let now_ov = Instant::now();
        let dt = now_ov
            .duration_since(rt.last_overlay_instant)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        rt.last_overlay_instant = now_ov;
        rt.overlay_frame = rt.overlay_frame.wrapping_add(1);
        let timing = FrameTiming {
            dt,
            elapsed: now_ov.duration_since(rt.start_instant).as_secs_f32(),
            frame: rt.overlay_frame,
        };

        // Update unified non-modal passive capture zone BEFORE `sample_frame()` so vanilla-mode
        // Pause Dock, Settings pill, and Settings bar never clobber one another's click area.
        let pause_dock_vis = pause_vis
            && !rt.pause_dashboard.replace_stock
            && !rt.editor.open
            && !rt.radio_panel.open
            && !rt.vehicle_panel.open
            && !rt.weapon_panel.open;
        let passive_zone = if alert_active {
            rt.alert_pill_visible().then(|| CustomAlertModal::stock_pill_rect(surface.width))
        } else if photo_active && !rt.editor.open {
            rt.photo_zone
        } else if saveload_pill_vis {
            Some(CustomSaveLoadMenu::stock_pill_rect(surface.width))
        } else if saveload_builtin_vis {
            Some(Rect::new(0.0, 0.0, surface.width, surface.height))
        } else if pause_dock_vis {
            Some(PauseDashboard::side_dock_rect(surface.width, surface.height))
        } else if render_game {
            rt.luau.game_capture_zone
        } else if help_pill_vis {
            Some(CustomHelpMenu::stock_pill_rect(surface.width))
        } else if pengvin_pill_vis && !rt.editor.open {
            Some(CustomPengvinMenu::stock_pill_rect(surface.width))
        } else if settings_pill_vis && !rt.editor.open {
            Some(CustomSettingsMenu::stock_pill_rect(surface.width))
        } else if settings_vis && !rt.editor.open {
            Some(settings_sidebar::bar_rect(surface.width))
        } else {
            None
        };
        rt.input.set_passive_capture_zone(passive_zone);

        // Only a scoped text editor can take exclusive Settings keyboard focus.
        if !alert_active && !settings_open
            && !pause_yielding_focus(&rt.pending_pause)
            && pause_vis && rt.pause_dashboard.replace_stock
        {
            rt.input.ensure_modal_focus(self.host.input());
        }

        let raw_btns = self.host.input().mouse_buttons();
        let mut pointer = rt.input.sample_frame(self.host.input(), raw_btns);
        let pack_gen = rt.packs.generation();
        let pack_list_meta: Vec<(String, String, bool)> = rt
            .packs
            .packs()
            .iter()
            .map(|p| (p.manifest.id.clone(), p.manifest.name.clone(), p.script_path.is_some()))
            .collect();
        let active_pack = rt.packs.active_pack();
        let pack_id = active_pack.manifest.id.clone();
        let pack_name = active_pack.manifest.name.clone();
        let pack_dir = active_pack.dir.clone();
        let script_source = active_pack.script_source.clone();
        let theme = active_pack.theme.resolve();
        let layout_clone = Arc::new(active_pack.layout.clone());
        let vehicle_snap = rt.game_state.vehicle.clone();
        let mut radio_snap = rt.game_state.radio.clone();
        radio_snap.spectrum = self.spectrum.sample();
        let weapon_snap = rt.game_state.weapons.clone();
        let hud_snap = rt.game_state.hud.clone();

        let RuntimeState {
            last_custom_renderer,
            keypad,
            packs,
            input,
            editor,
            pause_dashboard,
            settings_sidebar,
            custom_settings,
            custom_pengvin,
            custom_help,
            custom_saveload,
            vehicle_panel,
            radio_panel,
            weapon_panel,
            modular_hud,
            game_state,
            quick_select,
            vehicle_menu,
            prompts_bar,
            fonts,
            svg_atlas,
            luau,
            plugins,
            pending_pack_sync,
            pending_theme_broadcast,
            live_pause_rows,
            pending_help_select,
            custom_alert,
            alert,
            pending_alert_respond,
            alert_unresponsive_handle,
            saveload,
            pending_saveload,
            custom_photo,
            photo_actions,
            photo_slider_drive,
            photo_zone,
            pending_settings_tab,
            pending_settings_mutation,
            pending_qs_focus_slot,
            pending_qs_activation,
            wheel_generation,
            pending_pause,
            pending_wheel_activate,
            pending_wheel,
            vehicle_input,
            pending_replace_esc_sync,
            pending_settings_sidebar_sync,
            pending_custom_settings_sync,
            pending_custom_pengvin_sync,
            wheel_color_icons,
            ..
        } = &mut *rt;
        luau.load_pack(&pack_id, &pack_dir, pack_gen, script_source.as_deref());
        luau.drain_canvases(surface);
        luau.set_frame_widgets(Arc::clone(&layout_clone), radio_panel);
        self.sync_submenu_hooks(luau, custom_help.enabled, custom_saveload.enabled, custom_photo.enabled);
        let mut toggle_photo = false;
        let mut toggle_saveload = false;
        let mut text_request = None;
        if let Some(err) = luau.take_new_error() {
            self.host
                .log(LogLevel::Warn, &format!("viui: Luau error in '{pack_id}': {err}"));
            self.host.toast(&format!("VIUI Luau Error: {pack_id}"), 2400);
        }

        let mut handled = false;
        if alert_active && !editor.open && alert.can_render()
            && *alert_unresponsive_handle != Some(alert.handle)
        {
            luau.set_keys(keys.for_menu(KeyOwner::Alert));
            if luau.has_alert_hook() {
                let (claimed, actions) =
                    luau.render_alert(surface, fonts, svg_atlas, timing, pointer, &theme, alert);
                handled = claimed;
                if claimed && let Some(confirm) = actions.into_iter().find_map(|action| match action {
                    LuauAction::AlertRespond(confirm) if alert.can_respond(confirm) => Some(confirm),
                    _ => None,
                }) {
                    pending_alert_respond.get_or_insert((alert.handle, confirm));
                }
            }
            if !handled {
                handled = custom_alert.enabled;
                let output = if handled {
                    custom_alert.render_and_interact(surface, fonts, pointer, &theme, alert)
                } else {
                    CustomAlertModal::render_stock_pill(surface, pointer, &theme)
                };
                match output.action {
                    AlertUiAction::Respond(confirm) if alert.can_respond(confirm) => {
                        pending_alert_respond.get_or_insert((alert.handle, confirm));
                    }
                    AlertUiAction::ToggleCustom => custom_alert.enabled = !custom_alert.enabled,
                    _ => {}
                }
            }
        }
        self.hooks.set_alert_custom_mode(handled);
        if alert_active && !editor.open {
            if handled { *last_custom_renderer = Some((menu_generation, "alert")); }
            // Suppress both Photo panels behind the native or scripted exit dialog.
            self.hooks.set_photo_custom_mode(photo_active && (handled || alert.is_photo_exit()));
            luau.photo_capture_zone = None;
            custom_photo.reset_interaction();
            photo_actions.clear();
            *photo_slider_drive = None;
            *photo_zone = None;
            let mode = if handled {
                InputMode::HoldWheel
            } else {
                InputMode::HudPassive
            };
            input.sync_arbitration(self.host.input(), mode, !handled && passive_zone.is_some());
            luau.set_keys(MenuKeys::default());
            return;
        }

        if photo_active && !alert_active && !editor.open {
            luau.set_keys(keys.for_menu(KeyOwner::Photo));
            let photo = self.hooks.photo_telemetry(self.host.memory());
            let tab = photo.active_tab;
            let (handled, acts) = if luau.has_photo_hook() {
                luau.render_photo(surface, fonts, svg_atlas, timing, pointer, &theme, photo.clone())
            } else {
                (false, Vec::new())
            };
            if photo.ui_hidden {
                photo_actions.clear();
                *photo_slider_drive = None;
            }
            if handled {
                custom_photo.reset_interaction();
                *photo_zone = luau.photo_capture_zone.map(Rect::from_array);
                if !photo.ui_hidden {
                    photo_actions.extend(acts.into_iter().filter(|action| matches!(action,
                        LuauAction::PhotoSelectTab(_) | LuauAction::PhotoSelectRow(_)
                        | LuauAction::PhotoStep { .. } | LuauAction::PhotoSetFrac { .. }
                        | LuauAction::PhotoActivateRow(_) | LuauAction::PhotoAction(_)
                    )).map(|action| (tab, action)));
                }
            } else {
                luau.photo_capture_zone = None;
                let output = if custom_photo.enabled {
                    custom_photo.render_and_interact(surface, fonts, pointer, dt, &theme, &photo)
                } else if photo.ui_hidden {
                    Default::default()
                } else {
                    CustomPhotoMenu::render_stock_pill(surface, pointer, &theme)
                };
                *photo_zone = output.capture_zone;
                toggle_photo = output.hovered && output.action == PhotoUiAction::ToggleCustom;
                if let Some(action) = photo_action(output.action) {
                    photo_actions.push((tab, action));
                }
            }
            if handled || custom_photo.enabled {
                *last_custom_renderer = Some((menu_generation, "photo"));
            }
            self.hooks.set_photo_custom_mode(handled || custom_photo.enabled);
            input.set_passive_capture_zone(*photo_zone);
            luau.set_keys(MenuKeys::default());
            if toggle_photo {
                let enabled = !custom_photo.enabled;
                self.set_custom_photo(&mut rt, enabled);
            }
            return;
        }
        custom_photo.reset_interaction();
        photo_actions.clear();
        *photo_slider_drive = None;
        *photo_zone = None;
        luau.photo_capture_zone = None;
        self.hooks.set_photo_custom_mode(false);


        // Collect validated Luau actions across all render hooks and drain once below.
        let mut luau_actions_queue: Vec<LuauAction> = Vec::new();

        if let Some(map) = minimap {
            let handled = luau.has_minimap_hook() && {
                let (handled, actions) =
                    luau.render_minimap(surface, fonts, svg_atlas, timing, pointer, &theme, map);
                luau_actions_queue.extend(actions);
                handled
            };
            if !handled {
                hud_widgets::draw_minimap_frame(surface, map.rect, &theme, map.expanded);
            }
        }

        // 0. Independent Modular HUD Widgets (Luau override with safe Rust fallback).
        if hud_vis {
            let luau_drew_hud = if !editor.open && luau.has_hud_hook() {
                let (handled, acts) = luau.render_hud(
                    surface,
                    fonts,
                    svg_atlas,
                    timing,
                    pointer,
                    &theme,
                    &hud_snap,
                    modular_hud.mode.label(),
                    &radio_snap,
                    &vehicle_snap,
                );
                luau_actions_queue.extend(acts);
                handled
            } else {
                false
            };
            if !luau_drew_hud {
                let wanted_icon_path = packs.active_pack().wanted_icon_path.as_deref();
                modular_hud.render(
                    surface,
                    fonts,
                    &layout_clone,
                    &theme,
                    &hud_snap,
                    editor.open,
                    wanted_icon_path,
                    live_minimap.map(|m| m.norm),
                );
            }
        }

        let game_available = [
            pause_dashboard.game_enabled(PauseNavTarget::SaveGame, live_pause_rows),
            pause_dashboard.game_enabled(PauseNavTarget::LoadGame, live_pause_rows),
            pause_dashboard.game_enabled(PauseNavTarget::NewGame, live_pause_rows),
        ];
        let pause_context = |page| PauseViewContext {
            page,
            replace_stock: pause_dashboard.replace_stock,
            custom_settings: custom_settings.enabled,
            replace_wheel: weapon_panel.replace_stock_wheel,
            hud_mode: modular_hud.mode.label(),
            hud_active: modular_hud.is_active(),
            active_pack_id: &pack_id,
            active_pack_name: &pack_name,
            packs: &pack_list_meta,
            live_rows: live_pause_rows,
            activity: Some(&pause_dashboard.activity),
            game_available,
        };

        // The dashboard covers the drawer if the hook is missing or declines.
        let mut replace_game = false;
        if render_game && luau.has_game_hook() {
            luau.set_keys(keys.for_menu(KeyOwner::Game));
            let (handled, acts) = luau.render_game(
                surface,
                fonts,
                svg_atlas,
                timing,
                pointer,
                &theme,
                &pause_context("game"),
                &hud_snap,
                &radio_snap,
                &vehicle_snap,
            );
            replace_game = handled && self.hooks.is_game_interactive();
            if replace_game {
                luau_actions_queue.extend(acts);
            } else {
                luau.game_capture_zone = None;
            }
            input.set_passive_capture_zone(luau.game_capture_zone);
        }
        let stock_game = render_game && !replace_game && self.hooks.is_game_interactive();
        if stock_game {
            luau.game_capture_zone = Some(Rect::new(0., 0., surface.width, surface.height));
            input.set_passive_capture_zone(luau.game_capture_zone);
            replace_game = true;
        }
        self.hooks.set_game_custom_mode(replace_game);
        let mut legend_back = None;
        let mut replace_saveload = false;
        let mut keep_saveload_hidden = false;
        let mut saveload_modal_pointer = None;
        if !alert_active && saveload_active && !self.hooks.saveload_covered() && !editor.open {
            let current = self.hooks.saveload_current(saveload);
            if !current {
                custom_saveload.clear_confirm();
            }
            let modal = custom_saveload.has_confirm();
            let (script_keys, script_pointer) = if modal {
                (MenuKeys::default(), input::PointerFrame::default())
            } else {
                (keys.for_menu(KeyOwner::SaveLoad), pointer)
            };
            luau.set_keys(script_keys);
            let snapshot = if current {
                saveload.clone()
            } else {
                SaveLoadSnapshot {
                    active: true,
                    ..Default::default()
                }
            };
            let (handled, acts) = if luau.has_saveload_hook() && self.hooks.saveload_render_ready() {
                luau.render_saveload(surface, fonts, svg_atlas, timing, script_pointer, &theme, snapshot)
            } else {
                (false, Vec::new())
            };
            if modal && luau.has_saveload_hook() {
                // Discard even unsolicited actions from the underlying hook.
                keep_saveload_hidden = true;
                replace_saveload = current;
                saveload_modal_pointer = Some(pointer);
            } else if handled {
                keep_saveload_hidden = true;
                replace_saveload = current;
                for act in acts.into_iter().filter(|a| saveload_action_allowed(a, current)) {
                    match act {
                        LuauAction::SaveLoadBack => legend_back = Some(BackTarget::SaveLoad),
                        LuauAction::SaveLoadSelect(..)
                        | LuauAction::SaveLoadConfirm(..)
                        | LuauAction::SaveLoadDelete(..) => {
                            if pending_saveload.is_none() {
                                *pending_saveload = request_saveload_action(custom_saveload, saveload, act);
                                if custom_saveload.has_confirm() {
                                    // Show the dialog now without replaying the opening click.
                                    saveload_modal_pointer = Some(input::PointerFrame::default());
                                    break;
                                }
                            }
                        }
                        other => luau_actions_queue.push(other),
                    }
                }
            } else {
                // Fall back to the built-in Rust Save/Load menu whenever Luau is absent or declines.
                let output = if custom_saveload.enabled {
                    keep_saveload_hidden = true;
                    replace_saveload = current;
                    let loading = SaveLoadSnapshot { active: true, ..Default::default() };
                    custom_saveload.render_and_interact(
                        surface, fonts, pointer, &theme, if current { saveload } else { &loading },
                    )
                } else {
                    CustomSaveLoadMenu::render_stock_pill(surface, pointer, &theme)
                };
                match output.action {
                    SaveLoadUiAction::ToggleCustom => toggle_saveload = true,
                    SaveLoadUiAction::Back => legend_back = Some(BackTarget::SaveLoad),
                    action if pending_saveload.is_none() => *pending_saveload = queued_saveload_action(action),
                    _ => {}
                }
            }
        }
        self.hooks.set_saveload_custom_mode(keep_saveload_hidden);
        if !replace_saveload {
            *pending_saveload = None;
        }
        let mut help_back = false;
        let mut replace_help = false;
        if !alert_active && help_active && !editor.open {
            luau.set_keys(keys.for_menu(KeyOwner::Help));
            let help_snap = self.hooks.help_snapshot();
            if luau.has_help_hook() {
                let (handled, acts) = luau.render_help(
                    surface,
                    fonts,
                    svg_atlas,
                    timing,
                    pointer,
                    &theme,
                    help_snap.clone(),
                );
                replace_help = handled;
                if handled {
                    for act in acts {
                        match act {
                            LuauAction::HelpBack => help_back = true,
                            LuauAction::HelpSelect(cat, ord) => *pending_help_select = Some((cat, ord)),
                            other => luau_actions_queue.push(other),
                        }
                    }
                }
            }
            if !replace_help {
                if custom_help.enabled {
                    replace_help = true;
                    let raw_desc = (!help_snap.raw_description.is_empty())
                        .then_some(help_snap.raw_description.as_str());
                    let hout = custom_help.render_and_interact(
                        luau.keys(),
                        surface,
                        fonts,
                        pointer,
                        &theme,
                        &help_snap,
                        raw_desc,
                    );
                    match hout.action {
                        HelpUiAction::Select { cat, ord } => *pending_help_select = Some((cat, ord)),
                        HelpUiAction::Back => help_back = true,
                        HelpUiAction::ToggleCustom => {
                            custom_help.enabled = false;
                            self.sync_submenu_hooks(luau, false, custom_saveload.enabled, custom_photo.enabled);
                        }
                        HelpUiAction::None => {}
                    }
                } else {
                    let hout = CustomHelpMenu::render_stock_pill(surface, pointer, &theme);
                    if hout.action == HelpUiAction::ToggleCustom {
                        custom_help.enabled = true;
                        self.sync_submenu_hooks(luau, true, custom_saveload.enabled, custom_photo.enabled);
                    }
                }
            }
        }
        self.hooks.set_help_custom_mode(replace_help);
        if help_back && replace_help {
            legend_back = Some(BackTarget::Help);
        }
        if help_back || !replace_help {
            *pending_help_select = None;
        }
        // 1. Pause navigation and drawers (Luau override with Rust fallback).
        let draw_pause = pause_vis && !editor.open && !radio_panel.open && !vehicle_panel.open && !weapon_panel.open;
        let pause_root_rendered = draw_pause && pause_open && pause_dashboard.replace_stock;
        if pause_root_rendered {
            transitions::first_draw(menu_generation);
        }
        let mut drawer_back = false;
        if draw_pause || stock_game {
            luau.set_keys(keys.for_menu(if stock_game { KeyOwner::Game } else { KeyOwner::Pause }));
            let luau_drew_pause = if !stock_game && pause_dashboard.replace_stock && luau.has_pause_hook() {
                let pctx = pause_context("root");
                let (handled, acts) = luau.render_pause(
                    surface,
                    fonts,
                    svg_atlas,
                    timing,
                    pointer,
                    &theme,
                    &pctx,
                    &hud_snap,
                    &radio_snap,
                    &vehicle_snap,
                );
                luau_actions_queue.extend(acts);
                handled
            } else {
                false
            };
            if !luau_drew_pause {
                let pout = pause_dashboard.render_and_interact(
                    luau.keys(),
                    stock_game,
                    surface,
                    fonts,
                    pointer,
                    packs,
                    &theme,
                    pause_open,
                    custom_settings.enabled,
                    custom_saveload.enabled,
                    custom_photo.enabled,
                    weapon_panel.replace_stock_wheel,
                    modular_hud.mode.label(),
                    live_pause_rows,
                    self.host.input(),
                    !pause_yielding_focus(pending_pause),
                );
                if pout.consume_tool_click(&mut pointer) {
                    // Quick Select also derives a press from raw mouse state.
                    weapon_panel.sync_qs_left_down(raw_btns & crate::host::input::MOUSE_LEFT != 0);
                }
                drawer_back = pout.drawer_back;
                if pout.resume_game {
                    transitions::close_handoff();
                    *pending_pause = Some(Request::new(menu_generation, PauseAction::Resume));
                    self.host.log(LogLevel::Info, "viui: pause_click resume");
                }
                if let Some(row) = pout.activate_row {
                    self.host.log(
                        LogLevel::Info,
                        &format!(
                            "viui: pause_click row='{}' mission={}",
                            row.label, row.is_mission
                        ),
                    );
                    *pending_pause = Some(Request::new(menu_generation, PauseAction::Row {
                        row,
                        from_game: stock_game,
                    }));
                }
                if let Some(target) = pout.activate_native {
                    let action = if stock_game {
                        live_pause_rows.iter().find(|row| row.kind == PauseRowKind::GameSubdrawer
                            && row.actionable() && matches!((target, row.game_action),
                                (PauseNavTarget::SaveGame, Some("save")) |
                                (PauseNavTarget::LoadGame, Some("load")) |
                                (PauseNavTarget::NewGame, Some("new"))))
                            .map(|row| PauseAction::Row { row: row.clone(), from_game: true })
                    } else { Some(PauseAction::Navigate(target)) };
                    *pending_pause = action.map(|action| Request::new(menu_generation, action));
                    self.host
                        .log(LogLevel::Info, &format!("viui: pause_click target={target:?}"));
                }
                if pout.open_editor {
                    editor.open = true;
                }
                if pout.toggle_vehicle {
                    vehicle_panel.toggle();
                }
                if pout.toggle_radio {
                    radio_panel.toggle();
                    luau.set_frame_widgets(Arc::clone(&layout_clone), radio_panel);
                }
                if pout.open_hotbar {
                    weapon_panel.set_style(WeaponStyle::Hotbar);
                    if !weapon_panel.open { weapon_panel.toggle(); }
                }
                if pout.toggle_weapons {
                    weapon_panel.toggle();
                }
                if pout.toggle_replace_esc {
                    pause_dashboard.replace_stock = !pause_dashboard.replace_stock;
                    *pending_replace_esc_sync = true;
                }
                toggle_photo |= pout.toggle_custom_photo;
                toggle_saveload |= pout.toggle_custom_saveload;
                if pout.toggle_custom_settings {
                    custom_settings.enabled = !custom_settings.enabled;
                    *pending_custom_settings_sync = true;
                }
                if pout.toggle_replace_wheel {
                    weapon_panel.replace_stock_wheel = !weapon_panel.replace_stock_wheel;
                }
                if pout.toggle_modular_hud {
                    modular_hud.mode = modular_hud.mode.next();
                }
                if pout.pack_changed {
                    *pending_pack_sync = true;
                    *pending_theme_broadcast = true;
                }
            }
        }

        // 1b. Full 100% Custom GPU-Rendered Settings Menu (Luau override with safe Rust fallback).
        if pause_root_rendered {
            transitions::first_render(menu_generation);
        }
        let mut renderer = if replace_saveload { Some("saveload") }
            else if replace_help { Some("help") }
            else if replace_game { Some("game") }
            else if pause_root_rendered { Some("pause") }
            else { None };
        custom_settings.clear_list_diagnostics();
        custom_pengvin.clear_list_diagnostics();
        if (custom_settings_vis || custom_pengvin_vis) && !editor.open {
            renderer = Some(if custom_pengvin_vis { "pengvin" } else { "settings" });
            let host_page = custom_pengvin_vis;
            let menu = if host_page { &mut *custom_pengvin } else { &mut *custom_settings };
            let owner = if host_page { KeyOwner::Pengvin } else { KeyOwner::Settings };
            let input = self.host.input();
            let focused = input.window_focused();
            luau.set_keys(if focused && !menu.text_active() { keys.for_menu(owner) } else { MenuKeys::default() });
            let claimed = if menu.text_active() {
                false
            } else if host_page && luau.has_pengvin_hook() {
                let (handled, acts) = luau.render_pengvin(surface, fonts, svg_atlas, timing,
                    pointer, &theme, &menu.snapshot);
                luau_actions_queue.extend(acts);
                handled
            } else if !host_page && luau.has_settings_hook() {
                let (handled, acts) = luau.render_settings(surface, fonts, svg_atlas, timing,
                    pointer, &theme, &menu.snapshot);
                luau_actions_queue.extend(acts);
                handled
            } else { false };
            if !claimed {
                menu.modifiers(input.is_key_down(VK_LEFT), input.is_key_down(VK_RIGHT),
                    [VK_SHIFT, VK_LSHIFT, VK_RSHIFT].into_iter().any(|key| input.is_key_down(key)));
                let out = menu.render_and_interact(luau.keys(), surface, fonts, pointer, packs, &theme, focused);
                text_request = out.text;
                if let Some(tab) = out.select_tab { *pending_settings_tab = Some(tab); }
                if out.toggle_custom_mode {
                    menu.enabled = false;
                    if host_page { *pending_custom_pengvin_sync = true; }
                    else { *pending_custom_settings_sync = true; }
                }
                if let Some(m) = out.mutation {
                    if matches!(m, SettingsMutation::TriggerPengvinAction { .. } | SettingsMutation::TriggerAction { .. }) {
                        text_request = Some(TextRequest::Close);
                    }
                    menu.stop_revert();
                    pending_settings_mutation.push(&menu.snapshot, m);
                }
                if out.pack_changed {
                    *pending_pack_sync = true;
                    *pending_theme_broadcast = true;
                }
            }
        } else if pengvin_pill_vis && !editor.open {
            let pout = custom_pengvin.render_stock_pill(surface, pointer, &theme, true);
            if pout.toggle_custom_mode {
                custom_pengvin.enabled = true;
                *pending_custom_pengvin_sync = true;
            }
        } else if settings_pill_vis && !editor.open {
            let cout = custom_settings.render_stock_pill(surface, pointer, &theme, true);
            if cout.toggle_custom_mode {
                custom_settings.enabled = true;
                *pending_custom_settings_sync = true;
            }
        } else if settings_vis && !editor.open {
            let sout = settings_sidebar.render_and_interact(
                surface,
                fonts,
                pointer,
                packs,
                &theme,
                settings_open,
                if settings_is_pengvin { &custom_pengvin.snapshot.tabs } else { &custom_settings.snapshot.tabs },
                true,
            );
            if let Some(tab) = sout.select_tab {
                *pending_settings_tab = Some(tab);
            }
            if sout.toggle_sidebar_layout {
                settings_sidebar.enabled = !settings_sidebar.enabled;
                *pending_settings_sidebar_sync = true;
            }
            if sout.pack_changed {
                *pending_pack_sync = true;
                *pending_theme_broadcast = true;
            }
        }
        let _ = input;

        // Seamless transition curtain during inter-page swaps so raw blurred frames never flash.
        if curtain_active {
            if renderer.is_some() {
                transitions::settle_curtain(menu_generation, true, pause_root_rendered);
            } else if !luau.render_transition(surface, fonts, svg_atlas, timing, pointer, &theme) {
                surface.rect(
                    0.0,
                    0.0,
                    surface.width,
                    surface.height,
                    theme.surface_bg.with_alpha(0.96).to_array(),
                    0.0,
                );
            }
        }

        *last_custom_renderer = renderer.or(curtain_active.then_some("curtain"))
            .map(|name| (menu_generation, name));

        // 2. Interactive Vehicle Control Panel.
        if vehicle_panel.open {
            if let Some(cmd) = vehicle_panel.render_and_interact(
                surface,
                fonts,
                pointer,
                &layout_clone,
                &theme,
                &vehicle_snap,
                !editor.open,
            ) {
                if !game_state.queue_vehicle_cmd(cmd) {
                    self.host.log(LogLevel::Warn, "viui: vehicle command queue full");
                }
            }
        }

        // 3. PC Radio Interface.
        if radio_panel.open && owner != QuickSelectOwner::Vehicle {
            luau.set_keys(keys.for_menu(KeyOwner::Radio));
            luau_actions_queue.extend(render_radio_panel(
                luau, radio_panel, surface, fonts, svg_atlas, timing, pointer,
                &layout_clone, &theme, &radio_snap, &vehicle_snap, !editor.open,
            ));
        }

        // Reserve space only when the built-in radial view actually draws its legend.
        let mut wheel_footer = None;
        // Episodes retain physical navigation.
        if owner == QuickSelectOwner::Vehicle && let Some(menu) = vehicle_menu {
            let anchors = if let Some((anchors, actions)) = luau.render_vehicle_menu(
                surface, fonts, svg_atlas, timing, pointer, &theme, menu, &radio_snap,
            ) {
                if !actions.iter().any(|a| matches!(a, LuauAction::VehicleMenu(_)))
                    && let Some(a) = menu.pointer_action(pointer, surface.width, surface.height, false)
                {
                    vehicle_input.capture(menu, a, if pointer.left_pressed { "click" } else { "wheel" });
                }
                luau_actions_queue.extend(actions);
                anchors
            } else {
                if let Some(cmd) = menu.favorite_action(pointer, surface.width, surface.height, &radio_snap) {
                    game_state.queue_radio_cmd(cmd);
                } else if let Some(a) = menu.pointer_action(pointer, surface.width, surface.height, true) {
                    vehicle_input.capture(menu, a, if pointer.left_pressed { "click" } else { "wheel" });
                }
                VehicleMenuRenderer::render(surface, fonts, &theme, menu, pointer, &radio_snap)
            };
            self.hooks.publish_artwork(owner, menu.generation, anchors);
        } else if owner == QuickSelectOwner::Weapon {
            let left_down = (raw_btns & crate::host::input::MOUSE_LEFT) != 0;
            let luau_drew_wheel = if luau.has_wheel_hook() {
                let left_edge = pointer.left_pressed || (left_down && !weapon_panel.qs_prev_left_down());
                let (handled, acts, mut anchors) = luau.render_wheel(
                    surface,
                    fonts,
                    svg_atlas,
                    timing,
                    pointer,
                    left_edge,
                    &theme,
                    quick_select,
                    prompts_bar,
                    &hud_snap,
                    &radio_snap,
                    &vehicle_snap,
                    *wheel_color_icons,
                );
                if handled {
                    for anchor in &mut anchors { anchor.generation = *wheel_generation; }
                    self.hooks.publish_artwork(owner, *wheel_generation, anchors);
                }
                luau_actions_queue.extend(acts);
                if handled {
                    weapon_panel.sync_qs_left_down(left_down);
                }
                handled
            } else {
                false
            };
            if !luau_drew_wheel {
                wheel_footer = Some(weapon_panel::wheel_footer(surface));
                let frame = weapon_panel.render_from_quick_select(
                    surface,
                    fonts,
                    pointer,
                    left_down,
                    &theme,
                    quick_select,
                    prompts_bar,
                    *wheel_generation,
                    *wheel_color_icons,
                    weapon_panel::is_trunk_context(&weapon_snap),
                );
                self.hooks.publish_artwork(owner, *wheel_generation, frame.anchors);
                if frame.cancel_activation {
                    *pending_wheel_activate = None;
                }
                if let Some(slot_idx) = frame.focus_slot {
                    *pending_qs_focus_slot = Some(slot_idx + 1);
                }
                if let Some(act) = frame.action {
                    *pending_qs_activation = None;
                    *pending_wheel = Some((*wheel_generation, act));
                }
            }
        } else if weapon_panel.open {
            if weapon_panel.is_visibly_open() && weapon_panel.style() == WeaponStyle::RadialWheel {
                wheel_footer = Some(weapon_panel::wheel_footer(surface));
            }
            if let Some(cmd) = weapon_panel.render_and_interact(
                surface,
                fonts,
                pointer,
                &layout_clone,
                &theme,
                &weapon_snap,
                !editor.open,
            ) {
                game_state.queue_weapon_cmd(cmd);
            }
        }

        // 4b. Themed bottom-right instructional prompts bar (1:1 scene 0xE8EA_183F).
        if prompts_vis {
            let luau_drew_prompts = if luau.has_prompts_hook() {
                let (handled, acts) =
                    luau.render_prompts(surface, fonts, svg_atlas, timing, pointer, &theme, prompts_bar);
                luau_actions_queue.extend(acts);
                handled
            } else {
                false
            };
            if !luau_drew_prompts {
                hud_widgets::render_prompts_bar(
                    surface,
                    &layout_clone,
                    &theme,
                    prompts_bar,
                    editor.open,
                    wheel_footer,
                );
            }
        }

        // 4c. Unobtrusive borderless native-style keypad controls hint beside the 3D keypad.
        if keypad_hint_visible(
            keypad.is_active(),
            editor.open,
            pause_open,
            game_active,
            alert_active,
            radio_panel.open,
            weapon_panel.open,
            vehicle_panel.open,
        ) {
            keypad_input::render_hint(surface);
        }

        // Drain validated actions queued by Luau render hooks.
        for act in luau_actions_queue {
            match act {
                LuauAction::VehicleMenu(action) => {
                    if owner == QuickSelectOwner::Vehicle && let Some(menu) = vehicle_menu
                        && menu.allows(action)
                    {
                        vehicle_input.capture(menu, action, "luau");
                    }
                }
                LuauAction::ToggleTab | LuauAction::ActivateItem | LuauAction::UseHealth => {
                    if owner == QuickSelectOwner::Weapon {
                        *pending_qs_activation = None;
                        let action = match act {
                            LuauAction::ToggleTab => Some(QuickSelectAction::ToggleTab),
                            LuauAction::ActivateItem => {
                                quick_select.selection().map(QuickSelectAction::ActivateItem)
                            }
                            _ => Some(QuickSelectAction::UseHealth),
                        };
                        *pending_wheel = action.map(|action| (*wheel_generation, action));
                    }
                }
                LuauAction::SelectWheelSlot(idx_1based) => {
                    if pending_qs_activation
                        .as_ref()
                        .is_some_and(|req| req.action.target.index + 1 != idx_1based)
                    {
                        *pending_qs_activation = None;
                    }
                    *pending_qs_focus_slot = Some(idx_1based);
                }
                LuauAction::ActivateWheelSlot(idx_1based) => {
                    if let Some(target) = idx_1based.checked_sub(1).and_then(|i| quick_select.target(i)) {
                        *pending_qs_focus_slot = None;
                        *pending_qs_activation =
                            Some(Request::new(*wheel_generation, WheelActivation { target }));
                    }
                }
                LuauAction::TuneRadio(idx) => {
                    if let Some(station) = radio_snap.stations.get(idx) {
                        game_state.radio.active_index = station.index;
                        game_state.radio.active_hash = station.hash;
                        game_state.radio.radio_on = true;
                        game_state.queue_radio_cmd(RadioCommand::TuneStation {
                            index: Some(station.index),
                            hash: station.hash,
                        });
                    } else {
                        self.host.log(LogLevel::Warn, "viui: invalid radio station position");
                    }
                }
                LuauAction::RadioCommand(cmd) => {
                    // 0-frame optimistic Radio UI update; reconciled on the next 100ms live receiver scan.
                    match cmd {
                        RadioCommand::TuneStation { index, hash } => {
                            if hash != 0 {
                                game_state.radio.active_hash = hash;
                                if let Some(i) = index {
                                    game_state.radio.active_index = i;
                                }
                                game_state.radio.radio_on = true;
                            }
                        }
                        RadioCommand::TurnOn => game_state.radio.radio_on = true,
                        RadioCommand::TurnOff => game_state.radio.radio_on = false,
                        RadioCommand::TogglePause => game_state.radio.paused = !game_state.radio.paused,
                        RadioCommand::SetPaused(p) => game_state.radio.paused = p,
                        RadioCommand::SetVolume(v) => game_state.radio.volume = v.clamp(0.0, 1.0),
                        _ => {}
                    }
                    game_state.queue_radio_cmd(cmd);
                }
                LuauAction::RadioToggle => {
                    let next_on = !game_state.radio.radio_on;
                    game_state.radio.radio_on = next_on;
                    game_state.queue_radio_cmd(if next_on {
                        RadioCommand::TurnOn
                    } else {
                        RadioCommand::TurnOff
                    });
                }
                LuauAction::RadioToggleFavorite(hash) => {
                    radio_panel.toggle_favorite(hash);
                }
                LuauAction::RadioClose => radio_panel.close(),
                LuauAction::VehicleCmd(cmd) => {
                    if !vehicle_snap.in_vehicle || !game_state.queue_vehicle_cmd(cmd) {
                        self.host.log(LogLevel::Warn, "viui: vehicle command rejected (no vehicle or queue full)");
                    }
                }
                LuauAction::PauseResume => {
                    transitions::close_handoff();
                    *pending_pause = Some(Request::new(menu_generation, PauseAction::Resume));
                }
                LuauAction::PauseNav(ref name) => {
                    let target = match name.as_str() {
                        "map" => Some(PauseNavTarget::Map),
                        "game" => Some(PauseNavTarget::Game),
                        "save" => Some(PauseNavTarget::SaveGame),
                        "load" => Some(PauseNavTarget::LoadGame),
                        "new" => Some(PauseNavTarget::NewGame),
                        "help" => Some(PauseNavTarget::Help),
                        "photo" => Some(PauseNavTarget::PhotoStudio),
                        "settings" => Some(PauseNavTarget::Settings),
                        "pengvin" => Some(PauseNavTarget::Pengvin),
                        "exit" => Some(PauseNavTarget::ExitGame),
                        _ => None,
                    };
                    if let Some(t) = target {
                        *pending_pause = Some(Request::new(menu_generation, PauseAction::Navigate(t)));
                    }
                }
                LuauAction::PauseRowIndex(idx) => {
                    if let Some(row) = live_pause_rows.get(idx).filter(|row| row.actionable())
                        && match row.kind {
                            PauseRowKind::GameSubdrawer => game_active,
                            PauseRowKind::Mission => game_active || pause_open,
                            PauseRowKind::Core => pause_open,
                            _ => false,
                        }
                    {
                        *pending_pause = Some(Request::new(menu_generation, PauseAction::Row {
                            row: row.clone(),
                            from_game: game_active,
                        }));
                    }
                }
                LuauAction::OpenEditor => {
                    editor.open = true;
                }
                LuauAction::ToggleVehicle => {
                    vehicle_panel.toggle();
                }
                LuauAction::ToggleRadio => {
                    if owner != QuickSelectOwner::Vehicle {
                        radio_panel.toggle();
                    } else {
                        self.host.log(LogLevel::Info, "viui: use stock tab controls during vehicle quick select");
                    }
                }
                LuauAction::ToggleWeapons => {
                    weapon_panel.toggle();
                }
                LuauAction::ToggleReplaceEsc => {
                    pause_dashboard.replace_stock = !pause_dashboard.replace_stock;
                    *pending_replace_esc_sync = true;
                }
                LuauAction::ToggleCustomSettings => {
                    custom_settings.enabled = !custom_settings.enabled;
                    *pending_custom_settings_sync = true;
                }
                LuauAction::ToggleReplaceWheel => {
                    weapon_panel.replace_stock_wheel = !weapon_panel.replace_stock_wheel;
                }
                LuauAction::CycleModularHud => {
                    modular_hud.mode = modular_hud.mode.next();
                }
                LuauAction::SelectPack(ref id) => {
                    if let Some(idx) = packs.packs().iter().position(|p| p.manifest.id == *id)
                        && packs.select_pack(idx)
                    {
                        *pending_pack_sync = true;
                        *pending_theme_broadcast = true;
                    }
                }
                LuauAction::NextPack => {
                    if packs.select_next_pack() {
                        *pending_pack_sync = true;
                        *pending_theme_broadcast = true;
                    }
                }
                // Only handled callbacks for the owning page may queue these.
                LuauAction::HelpBack
                | LuauAction::SaveLoadBack
                | LuauAction::HelpSelect(..)
                | LuauAction::SaveLoadSelect(..)
                | LuauAction::SaveLoadConfirm(..)
                | LuauAction::SaveLoadDelete(..)
                | LuauAction::PhotoSelectTab(..)
                | LuauAction::PhotoSelectRow(..)
                | LuauAction::PhotoSetFrac { .. }
                | LuauAction::PhotoActivateRow(..)
                | LuauAction::PhotoStep { .. }
                | LuauAction::PhotoAction(..)
                | LuauAction::AlertRespond(..) => {}
                LuauAction::SettingsSelectTab(idx) => {
                    if settings_is_pengvin {
                        custom_pengvin.snapshot.optimistic_select_tab(idx);
                    } else {
                        custom_settings.snapshot.optimistic_select_tab(idx);
                    }
                    *pending_settings_tab = Some(idx);
                }
                LuauAction::SettingsBack => {
                    legend_back = Some(if settings_is_pengvin { BackTarget::Pengvin } else { BackTarget::Settings });
                }
                LuauAction::SettingsToggleStock => {
                    if self.hooks.settings_is_pengvin() {
                        custom_pengvin.enabled = false;
                        *pending_custom_pengvin_sync = true;
                    } else {
                        custom_settings.enabled = false;
                        *pending_custom_settings_sync = true;
                    }
                }
                LuauAction::SettingsRestoreFocused(intended) => {
                    let snap = if settings_is_pengvin { &custom_pengvin.snapshot } else { &custom_settings.snapshot };
                    if let Some(m) = snap.restore_focused(intended) {
                        pending_settings_mutation.push(snap, m);
                    }
                }
                LuauAction::SettingsMutation(m) => {
                    let snap = if settings_is_pengvin { &mut custom_pengvin.snapshot } else { &mut custom_settings.snapshot };
                    pending_settings_mutation.push(snap, m);
                    snap.optimistic_apply(m);
                }
            }
        }

        // 5. External `viui-sdk` plugin panels.
        let mut dispatched_actions = Vec::new();
        if any_plugin_visible {
            let mut offset_y = 64.0_f32;
            for panel in &plugins.panels {
                if !panel.visible {
                    continue;
                }
                let w = 260.0_f32;
                let h = 56.0 + (panel.buttons.len() as f32) * 36.0;
                let rect = Rect::new(24.0, offset_y, w, h.max(88.0));
                offset_y += h + 14.0;
                draw_panel_shell(surface, fonts, rect, &panel.title, &panel.plugin_id, &theme);
                for (i, btn) in panel.buttons.iter().enumerate() {
                    let br =
                        Rect::new(rect.x + 12.0, rect.y + 46.0 + i as f32 * 34.0, w - 24.0, 28.0);
                    let hov = !editor.open && br.contains(pointer.x, pointer.y);
                    draw_button(surface, br, &btn.label, btn.active, hov, btn.enabled, &theme);
                    if !editor.open && btn.enabled && pointer.left_pressed && hov {
                        dispatched_actions.push(PanelActionEvent {
                            plugin_id: panel.plugin_id.clone(),
                            panel_id: panel.panel_id.clone(),
                            button_id: btn.id.clone(),
                        });
                    }
                }
            }
        }

        // 6. Live HUD Layout & Theme Editor on top when open.
        if editor.open {
            let discovered = self.hooks.discovered_movies();
            let veh_open = vehicle_panel.open;
            let live_minimap_rect = live_minimap
                .map(|live| minimap_rect_px(live, surface.width, surface.height));
            let ed_out = editor.render_and_interact(
                surface,
                fonts,
                pointer,
                packs,
                &discovered,
                veh_open,
                live_minimap_rect,
            );
            if ed_out.toggle_vehicle_panel {
                vehicle_panel.toggle();
            }
            if ed_out.close_editor {
                editor.close();
            }
            if let Some(msg) = ed_out.toast {
                self.host.toast(&msg, 2400);
            }
            if ed_out.pack_changed {
                *pending_pack_sync = true;
                *pending_theme_broadcast = true;
            }
        }
        // Keep the host question above every scripted draw call.
        if let Some(p) = saveload_modal_pointer {
            let output = custom_saveload.render_confirm(surface, fonts, p, &theme, saveload);
            *pending_saveload = queued_saveload_action(output.action);
        }
        luau.set_keys(MenuKeys::default());
        if let Some(request) = text_request {
            self.request_text(&mut rt, request);
        }
        if settings_open && ((custom_settings_vis || custom_pengvin_vis)
            && !rt.settings_menu(settings_is_pengvin).enabled || rt.pending_pack_sync) {
            rt.interrupt_settings(&self.host);
        }
        if drawer_back && self.hooks.is_game_interactive() {
            self.request_drawer_cancel(&mut rt);
        }
        if let Some(target) = legend_back {
            self.ui_back(&mut rt, menu_generation, Some(target));
        }
        if toggle_photo {
            let enabled = !rt.custom_photo.enabled;
            self.set_custom_photo(&mut rt, enabled);
        }
        if toggle_saveload {
            let enabled = !rt.custom_saveload.enabled;
            self.set_custom_saveload(&mut rt, enabled);
        }
        drop(rt);
        for action in dispatched_actions {
            match serde_json::to_string(&action) {
                Ok(payload) => self.emit_plugin_event(TOPIC_PANEL_ACTION, &payload),
                Err(err) => self.host.log(LogLevel::Warn, &format!("viui: panel event serialization failed: {err}")),
            }
        }
    }

    pub fn on_gamepad(&self, slot: u32, connected: bool, pad: &mut Pad) -> u32 {
        if pad_back_edge(&self.pad_back_held, slot, connected, pad.buttons)
            && self.enabled.load(Ordering::Relaxed)
            && let Ok(mut rt) = self.rt.lock()
        {
            self.refresh_back_intent(&mut rt);
        }
        0 // Observe the press without masking native Back.
    }

    pub fn on_key(&self, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
        if !self.enabled.load(Ordering::Relaxed) {
            if !down && let Ok(mut rt) = self.rt.lock() {
                return rt.keypad.key(vk, false, repeats, false, false) || rt.settings_input.consume(vk, false);
            }
            return false;
        }
        let Ok(mut rt) = self.rt.lock() else {
            return false;
        };

        if self.keypad_key(&mut rt, vk, down, repeats, false) { return true; }
        if self.settings_key(&mut rt, vk, down, repeats, modifiers) { return true; }
        let edge = down && repeats == 0;
        if vk == 0x58 && rt.game_state.vehicle.in_vehicle && !rt.editor.open && !rt.alert.active {
            if edge {
                rt.vehicle_released = false;
                if rt.radio_panel.open && rt.replace_stock_vehicle_menu {
                    rt.radio_panel.close();
                    rt.input.clear_edges();
                    rt.pending_keys = PendingKeys::default();
                }
            } else if !down && rt.vehicle_menu.is_some() {
                // Stop forwarding inputs on X release, but keep suppression active until the native page detaches.
                rt.vehicle_input.cancel("x_released");
                rt.vehicle_released = true;
                rt.vehicle_menu = None;
                rt.input.clear_edges();
                self.hooks.clear_quick_select_anchors(QuickSelectOwner::Vehicle);
            }
        }
        // Leave physical vehicle navigation and dismissal with the native controller.
        if rt.vehicle_menu.is_some() && rt.quick_select_allowed(&self.hooks) {
            return false;
        }
        let nav = matches!(vk, VK_Q | VK_E | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_RETURN);
        if !rt.editor.open && (rt.alert.active || self.hooks.is_alert_active()) {
            // Escape belongs to the title. Do not also expose it as a scripted response edge.
            if vk == VK_ESCAPE || !rt.alert.can_render() || !self.hooks.is_alert_custom()
                || rt.alert_unresponsive_handle == Some(rt.alert.handle)
            {
                return false;
            }
            rt.pending_keys.record(KeyOwner::Alert, vk, down, repeats);
            if vk == VK_RETURN && edge && rt.alert_respond_deadline.is_none() {
                let handle = rt.alert.handle;
                rt.pending_alert_respond.get_or_insert((handle, true));
            }
            return matches!(vk, VK_LEFT | VK_RIGHT | VK_RETURN);
        }

        if vk == VK_ESCAPE && down && repeats == 0 && !rt.editor.open && !self.hooks.is_map_open()
            && !self.hooks.is_alert_active()
        {
            if !self.refresh_back_intent(&mut rt)
                && !self.hooks.is_any_pause_menu_open() && !rt.radio_panel.open
                && !rt.weapon_panel.open && !rt.vehicle_panel.open
            {
                transitions::open_intent();
            }
        }

        if self.hooks.is_photo_page_active() && !rt.editor.open {
            if self.hooks.is_photo_custom() { rt.pending_keys.record(KeyOwner::Photo, vk, down, repeats); }
            if down && repeats == 0 && matches!(
                vk, VK_Q | VK_E | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_RETURN | VK_ESCAPE | VK_SPACE
            ) {
                rt.reset_photo();
            }
            return false;
        }

        // Intercept `Tab` (short-press quick-draw/holster, hold-to-open Custom Radial Wheel).
        // Vehicle trunk / loadout prompts open VIUI's custom wheel in Trunk Loadout mode instead
        // of bouncing into the vanilla wheel.
        let pause_root = self.hooks.is_pause_root_active();
        let any_pause = self.hooks.is_any_pause_menu_open();
        let (effective_trunk_prompt, passthrough_prompt, native_wheel, prompts) =
            self.eval_tab_prompt_state(&rt);
        let trunk_prompt = prompts.trunk_prompt_active;
        let prompt_active = prompts.tab_prompt_active;
        let near_trunk = rt.game_state.weapons.near_trunk || rt.game_state.weapons.trunk_door_open;
        rt.game_state.set_trunk_prompt_active(effective_trunk_prompt);
        if vk == VK_TAB
            && down
            && repeats == 0
            && rt.weapon_panel.replace_stock_wheel
            && rt.weapon_panel.style() == WeaponStyle::RadialWheel
            && !any_pause
            && !rt.editor.open
            && !passthrough_prompt
            && !native_wheel
            && !rt.tab_passthrough_held
        {
            let now = Instant::now();
            rt.qs_closing = Some((
                QuickSelectOwner::Weapon,
                now + Duration::from_millis(350),
                now + Duration::from_millis(500),
            ));
            self.hooks.clear_quick_select_anchors(QuickSelectOwner::Weapon);
        }
        if vk == VK_TAB
            && rt.weapon_panel.replace_stock_wheel
            && rt.weapon_panel.style() == WeaponStyle::Hotbar
            && !rt.game_state.vehicle.in_vehicle
            && !any_pause
            && !rt.editor.open
            && !native_wheel
            && !rt.tab_passthrough_held
            && (!passthrough_prompt || rt.weapon_panel.tab_held)
        {
            if down {
                if repeats == 0 {
                    rt.vehicle_panel.close();
                    rt.radio_panel.close();
                    let snap_clone = rt.game_state.weapons.clone();
                    rt.weapon_panel.open_hold_for(&snap_clone);
                }
            } else if rt.weapon_panel.tab_held {
                let RuntimeState {
                    weapon_panel,
                    game_state,
                    ..
                } = &mut *rt;
                if let Some(cmd) = weapon_panel.release_hold(&game_state.weapons) {
                    game_state.queue_weapon_cmd(cmd);
                }
            }
            return true;
        }
        if vk == VK_TAB && down && repeats == 0 && (passthrough_prompt || native_wheel) {
            self.host.log(
                LogLevel::Info,
                &format!(
                    "viui: tab passthrough near_trunk={near_trunk} trunk_prompt={trunk_prompt} prompt_active={prompt_active} native_wheel={native_wheel} labels={:?}",
                    prompts.active_cprompt_labels
                ),
            );
        }
        if vk == VK_TAB && !down {
            if passthrough_prompt || native_wheel {
                rt.tab_passthrough_held = true;
                rt.tab_passthrough_until = Instant::now() + Duration::from_millis(350);
            } else {
                rt.tab_passthrough_held = false;
            }
        }

        if self.hooks.is_saveload_page_active() && !rt.editor.open {
            let builtin = rt.custom_saveload.enabled && !rt.luau.has_saveload_hook()
                && !self.hooks.saveload_covered();
            let custom = !self.hooks.saveload_covered() && (builtin || self.hooks.is_saveload_custom());
            let current = self.hooks.saveload_current(&rt.saveload);
            if custom && rt.custom_saveload.has_confirm() {
                rt.pending_keys = PendingKeys::default();
                if edge {
                    let RuntimeState { custom_saveload, saveload, pending_saveload, .. } = &mut *rt;
                    if current {
                        *pending_saveload = saveload_key(custom_saveload, saveload, vk, false);
                    } else {
                        custom_saveload.clear_confirm();
                        *pending_saveload = None;
                    }
                    rt.saveload_esc_held = vk == VK_ESCAPE;
                }
                return true;
            }
            if vk == VK_ESCAPE && rt.saveload_esc_held && !edge {
                rt.saveload_esc_held = down;
                return true;
            }
            let scripted = rt.luau.has_saveload_hook() && custom && current;
            let script_modal = scripted && edge && matches!(vk, VK_RETURN | VK_DELETE | VK_UP | VK_DOWN)
                && rt.luau.saveload_has_confirm() != Ok(false);
            if custom && !matches!(vk, VK_DELETE | VK_RETURN) && !script_modal {
                rt.pending_keys.record(KeyOwner::SaveLoad, vk, down, repeats);
            }
            if vk == VK_ESCAPE {
                rt.pending_saveload = None;
                let dismiss = edge && custom && rt.luau.has_saveload_hook()
                    && rt.luau.dismiss_saveload_confirm() == Ok(true);
                rt.saveload_esc_held = dismiss;
                rt.custom_saveload.clear_confirm();
                return dismiss;
            }
            if (builtin || scripted) && matches!(vk, VK_UP | VK_DOWN | VK_RETURN | VK_DELETE) {
                if current && edge && rt.pending_saveload.is_none() {
                    let RuntimeState { custom_saveload, saveload, pending_saveload, .. } = &mut *rt;
                    *pending_saveload = saveload_key(custom_saveload, saveload, vk, script_modal);
                }
                return true;
            }
            return false;
        }

        if !rt.editor.open {
            if self.hooks.is_map_open() { return false; }
            if self.hooks.is_help_custom() && self.hooks.is_help_topmost() {
                rt.pending_keys.record(KeyOwner::Help, vk, down, repeats);
                if vk == VK_ESCAPE {
                    rt.pending_help_select = None;
                } else if edge && matches!(vk, VK_Q | VK_E | VK_UP | VK_DOWN) {
                    rt.pending_help_select = custom_help::keyboard_select(&self.hooks.help_snapshot(), vk);
                }
                return nav;
            }
            if self.hooks.is_settings_open() {
                let pengvin = self.hooks.settings_is_pengvin();
                let custom = if pengvin { rt.custom_pengvin.enabled } else { rt.custom_settings.enabled };
                if self.hooks.is_settings_modal_open() || !custom || !self.host.input().window_focused() {
                    return false;
                }
                rt.pending_keys.record(if pengvin { KeyOwner::Pengvin } else { KeyOwner::Settings }, vk, down, repeats);
                if edge {
                    let snap = if pengvin { &rt.custom_pengvin.snapshot } else { &rt.custom_settings.snapshot };
                    if let Some(cur) = snap.tabs.iter().position(|tab| tab.index == snap.active_tab)
                        && let Some(next) = custom_settings::tab_step(vk, pengvin, cur, snap.tabs.len())
                    {
                        rt.pending_settings_tab = Some(snap.tabs[next].index);
                    }
                }
                if nav || (!pengvin && matches!(vk, 0x5A | 0x43)) { return true; }
                return false; // Native Back handles nested pages and pending changes.
            } else if rt.radio_panel.open {
                rt.pending_keys.record(KeyOwner::Radio, vk, down, repeats);
                if nav || (vk == VK_R && rt.luau.has_radio_hook()) { return true; }
            } else if (pause_root || self.hooks.is_game_interactive())
                && rt.pause_dashboard.replace_stock && rt.pause_dashboard.enabled
                && !rt.weapon_panel.open && !rt.vehicle_panel.open
                && !pause_yielding_focus(&rt.pending_pause)
            {
                rt.pending_keys.record(if pause_root { KeyOwner::Pause } else { KeyOwner::Game }, vk, down, repeats);
                if pause_root && drawer_cancel_key(vk, down, repeats) && rt.pause_dashboard.leave_game() {
                    rt.pending_keys = PendingKeys::default();
                    return true;
                }
                if nav { return true; }
            }
        }

        if !down || repeats > 0 {
            return false;
        }

        if vk == VK_ESCAPE {
            if rt.editor.open {
                rt.editor.close();
                return true;
            }
            if rt.radio_panel.open {
                rt.radio_panel.close();
                return true;
            }
            if rt.weapon_panel.open {
                rt.weapon_panel.close();
                return true;
            }
            if rt.vehicle_panel.open {
                rt.vehicle_panel.close();
                return true;
            }
            if pause_root && rt.pause_dashboard.replace_stock && rt.pause_dashboard.enabled {
                transitions::close_handoff();
                rt.pending_pause = Some(Request::menu(PauseAction::Resume));
                return true;
            }
        }
        if drawer_cancel_key(vk, down, repeats) && !rt.editor.open {
            rt.pending_game_target = None;
            if self.hooks.is_game_interactive() {
                // The next tick samples the native owner before dispatch. Never inject or eat Back.
                transitions::handoff();
                self.request_drawer_cancel(&mut rt);
                return false;
            }
        }

        // Direct `0`–`9` weapon slot equip & wheel contextual shortcuts while open.
        if rt.weapon_panel.open && !rt.editor.open {
            if vk == VK_R {
                rt.weapon_panel.flip_tab();
                return true;
            }
            if vk == VK_F {
                if rt.weapon_panel.tab == weapon_panel::WheelTab::Weapons
                    && weapon_panel::is_trunk_context(&rt.game_state.weapons)
                {
                    rt.weapon_panel.tab_action_fired = true;
                    rt.game_state.queue_weapon_cmd(WeaponCommand::StowLongarms);
                    return true;
                }
                let snap = rt.game_state.weapons.clone();
                if let Some(cmd) = rt.weapon_panel.use_medicine_slot(&snap, 0) {
                    rt.game_state.queue_weapon_cmd(cmd);
                    return true;
                }
            }
            if vk == 0x47 {
                // `G`: second bottom-left quick-use medicine card (e.g. Adrenaline).
                let snap = rt.game_state.weapons.clone();
                if let Some(cmd) = rt.weapon_panel.use_medicine_slot(&snap, 1) {
                    rt.game_state.queue_weapon_cmd(cmd);
                    return true;
                }
            }
            if vk == VK_E {
                if rt.weapon_panel.tab == weapon_panel::WheelTab::Items {
                    let snap = rt.game_state.weapons.clone();
                    if let Some(cmd) = rt.weapon_panel.trigger_hovered_action(&snap) {
                        rt.game_state.queue_weapon_cmd(cmd);
                    }
                    return true;
                } else if weapon_panel::is_trunk_context(&rt.game_state.weapons) {
                    rt.game_state.queue_weapon_cmd(WeaponCommand::TakeAmmoPack);
                    return true;
                }
            }
            if vk == VK_BACK
                && rt.weapon_panel.tab == weapon_panel::WheelTab::Weapons
                && weapon_panel::is_trunk_context(&rt.game_state.weapons)
            {
                let snap = rt.game_state.weapons.clone();
                if let Some(cmd) = rt.weapon_panel.select_throwable(&snap) {
                    rt.game_state.queue_weapon_cmd(cmd);
                }
                return true;
            }
            if (VK_0..=VK_9).contains(&vk) {
                let slot = (vk - VK_0) as usize;
                if let Some(cmd) = rt.weapon_panel.select_slot(&rt.game_state.weapons, slot) {
                    rt.game_state.queue_weapon_cmd(cmd);
                    return true;
                }
            }
        }

        false
    }

    pub fn on_mouse(&self, buttons: u8, dx: i32, dy: i32, wheel: i32) -> bool {
        if !self.enabled.load(Ordering::Relaxed) {
            return false;
        }
        if let Ok(mut rt) = self.rt.lock() {
            let mode = self.current_input_mode(&rt);
            if mode == InputMode::HudPassive
                && self.hooks.quick_select_owner() == QuickSelectOwner::Weapon
            {
                return rt.input.on_wheel_click(buttons);
            }
            let live_interactive = mode != InputMode::HudPassive;
            rt.input
                .on_mouse(buttons, dx, dy, wheel, live_interactive)
        } else {
            false
        }
    }

    /// The port must quiesce frame callbacks and audio producers before shutdown.
    pub fn shutdown(&self) {
        {
            let mut active = LIVE_INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
            if !std::ptr::eq(active.as_ptr(), self) {
                return;
            }
            *active = std::sync::Weak::new();
        }
        if self.spectrum.shutdown().is_err() {
            self.host.log(LogLevel::Warn, "viui: spectrum worker panicked");
        }
        let subs = std::mem::take(&mut *self.sub_handles.lock().unwrap_or_else(|e| e.into_inner()));
        for handle in subs {
            self.host.events().unsubscribe(handle);
        }
        if let Ok(mut rt) = self.rt.lock() {
            rt.interrupt_settings(&self.host);
            self.release_input(&mut rt);
            rt.editor.close();
            rt.vehicle_panel.close();
            rt.radio_panel.close();
            rt.weapon_panel.close();
            rt.game_state.reset_slowmo(self.host.natives());
            rt.game_state.unfreeze_radio_on_shutdown(self.host.natives());
            rt.input.release_all(self.host.input());
            let RuntimeState { radio_logos, svg_atlas, .. } = &mut *rt;
            if let Err(e) = radio_logos.finish(svg_atlas) {
                self.host.log(LogLevel::Warn, &format!("viui: logo shutdown: {e}"));
            }
        }
        keypad_trace::uninstall(&self.host);
        self.hooks.uninstall(&self.host);
    }
}

fn with_mod(user: usize, f: impl FnOnce(&ViuiMod)) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(m) = live_instance().filter(|m| m.session == user) {
            f(&m);
        }
    }));
}

extern "C" fn on_enabled_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.enabled.store(value, Ordering::SeqCst);
        m.hooks.set_enabled(value, m.host.memory());
        if !value
            && let Ok(mut rt) = m.rt.lock()
        {
            rt.interrupt_settings(&m.host);
            rt.custom_settings.end_session();
            rt.custom_pengvin.end_session();
            m.release_input(&mut rt);
            rt.pending_pause = None;
            rt.drawer = PauseDrawer::default();
            rt.clear_game_capture();
            rt.settings_option_cache.clear();
            rt.pending_wheel_activate = None;
            rt.pending_qs_activation = None;
            rt.editor.close();
            rt.vehicle_panel.close();
            rt.radio_panel.close();
            rt.weapon_panel.close();
            rt.input.release_all(m.host.input());
        }
    });
}

extern "C" fn on_hot_reload_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.hot_reload_enabled.store(value, Ordering::SeqCst);
    });
}

extern "C" fn on_pause_dashboard_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock() {
            rt.pause_dashboard.enabled = value;
            m.sync_pause_mode(&mut rt);
        }
    });
}

extern "C" fn on_replace_esc_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock() {
            rt.pause_dashboard.replace_stock = value;
            m.sync_pause_mode(&mut rt);
        }
    });
}

extern "C" fn on_replace_wheel_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock() {
            rt.weapon_panel.replace_stock_wheel = value;
        }
    });
}

extern "C" fn on_settings_sidebar_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.hooks.set_settings_sidebar(value, m.host.memory());
        if let Ok(mut rt) = m.rt.lock() {
            rt.settings_sidebar.enabled = value;
        }
    });
}

extern "C" fn on_custom_settings_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.hooks.set_custom_settings_mode(value, m.host.memory());
        if let Ok(mut rt) = m.rt.lock() {
            rt.custom_settings.enabled = value;
            if !value { rt.interrupt_settings(&m.host); }
        }
    });
}

extern "C" fn on_modular_hud_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock() {
            rt.modular_hud.mode = if value {
                HudDisplayMode::Dynamic
            } else {
                HudDisplayMode::Off
            };
        }
    });
}

extern "C" fn on_modular_hud_always_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock()
            && rt.modular_hud.mode != HudDisplayMode::Off
        {
            rt.modular_hud.mode = if value {
                HudDisplayMode::AlwaysOn
            } else {
                HudDisplayMode::Dynamic
            };
        }
    });
}

extern "C" fn on_custom_prompts_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock() {
            rt.custom_prompts_bar = value;
        }
    });
}

extern "C" fn on_wheel_no_slowmo_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock() {
            rt.wheel_slowmo_disabled = value;
        }
    });
}

extern "C" fn on_wheel_color_icons_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock() {
            rt.wheel_color_icons = value;
        }
    });
}

fn classify_weapon_icon(name: &str, slot_idx: usize) -> &'static str {
    let low = name.to_ascii_lowercase();
    if low.contains("revolver") || low.contains("morgan") || low.contains("magnum") {
        "revolver"
    } else if low.contains("shotgun") || low.contains("pump") || low.contains("moreland") || low.contains("laird") || low.contains("hobo") {
        "shotgun"
    } else if low.contains("sniper") || low.contains("marksman") || low.contains("longshot") {
        "sniper"
    } else if low.contains("smg") || low.contains("uzi") || low.contains("micro") || low.contains("dw-9") || low.contains("submachine") {
        "smg"
    } else if low.contains("rifle") || low.contains("duke") || low.contains("carbine") || low.contains("556") {
        "rifle"
    } else if low.contains("pistol") || low.contains("es9") || low.contains("9mm") || low.contains("glr") {
        "pistol"
    } else if low.contains("c4") || low.contains("sticky") || low.contains("bomb") || low.contains("grenade") || low.contains("molotov") || low.contains("mine") || low.contains("smoke") {
        "explosive"
    } else if low.contains("knife") || low.contains("bat") || low.contains("machete") || low.contains("crowbar") {
        "melee"
    } else if low.contains("unarmed") || low.contains("fist") {
        "unarmed"
    } else if low.contains("fishing") || low.contains("flashlight") || low.contains("binoc") || low.contains("camera") {
        "equipment"
    } else {
        match slot_idx {
            0 => "pistol",
            1 => "revolver",
            2 => "unarmed",
            3 => "equipment",
            4 => "rifle",
            5 => "melee",
            6 => "shotgun",
            7 => "explosive",
            _ => "pistol",
        }
    }
}

// Only carry a previously observed label across frames of the very same
// native card. Neither a sector ordinal nor inventory order identifies it.
fn enrich_quick_select_slots(
    qs: &mut QuickSelectSnapshot,
    previous: &QuickSelectSnapshot,
    weapons: &state::WeaponSnapshot,
) {
    if !qs.open {
        return;
    }
    for i in 0..qs.slots.len() {
        let Some(target) = qs.target(i) else { continue };
        let same = previous.target(i) == Some(target) && qs.slots[i].icon_texture != 0;
        if same && qs.slots[i].item_name.is_empty() {
            qs.slots[i].item_name.clone_from(&previous.slots[i].item_name);
        }
    }

    if let Some(target) = qs.selection() {
        let i = target.index;
        // Navigation can precede the center binding. Do not copy the outgoing
        // card's caption or subtitle onto a different card during that interval.
        if !qs.center_title.is_empty()
            && qs.slots[i].item_name == qs.center_title
            && qs
                .slots
                .iter()
                .enumerate()
                .any(|(j, other)| i != j && other.item_name == qs.center_title)
        {
            qs.slots[i].item_name.clear();
            qs.slots[i].subtitle.clear();
            qs.slots[i].can_accept = false;
            qs.selected_slot = None;
            qs.center_title.clear();
            qs.center_subtitle.clear();
        }
    }

    // Stock single-item cards can open without focus or a cycle caption.
    // Read equipment independently. A missing focus never selects a card.
    qs.in_hand.clear();
    let current = weapons.weapons.iter().find(|w| {
        weapons.ready
            && qs.tab == QuickSelectTab::Weapons
            && !w.in_trunk
            && w.hash != 0
            && w.hash == weapons.current_hash
    });
    if let Some(entry) = current {
        qs.in_hand.clone_from(&entry.name);
    }

    // Only a unique exact localized label identifies a named card. Badges
    // and textual toggle values are not equipment state.
    use state::WheelCategory::*;
    for slot in &mut qs.slots {
        slot.equipped = false;
        let name = slot.item_name.trim();
        if !slot.occupied || name.is_empty() {
            continue;
        }
        let category = match qs.tab {
            QuickSelectTab::Weapons => {
                let mut entries = weapons.weapons.iter().filter(|w| w.name.trim() == name);
                let Some(entry) = entries.next() else { continue };
                if entries.next().is_some() {
                    continue;
                }
                slot.equipped = !entry.in_trunk && current.is_some_and(|w| entry.hash == w.hash);
                entry.category
            }
            QuickSelectTab::Items => {
                let mut entries = weapons.inventory_items.iter().filter(|it| it.name.trim() == name);
                let Some(entry) = entries.next() else { continue };
                if entries.next().is_some() {
                    continue;
                }
                slot.equipped = entry.is_equipped;
                entry.category
            }
        };
        slot.icon_kind = match category {
            Unarmed => "unarmed",
            Sidearm => "pistol",
            Smg => "smg",
            Longarm | Heavy => "rifle",
            Melee => "melee",
            Throwable => "explosive",
            Tool => "equipment",
            Mask => "mask",
            Hat => "hat",
            Glasses => "glasses",
            BodyArmor => "armor",
            Outfit => "outfit",
            Accessory => "accessory",
            Clothing => "gear",
            Consumable | Medicine | Food => "",
        }
        .into();
    }
    let Some(current) = current else { return };
    match qs.slots.iter().filter(|slot| slot.equipped).count() {
        0 => {
            if let Some(index) = weapon_panel::single_carried_card(qs, weapons, current) {
                qs.slots[index].equipped = true;
            }
        }
        1 => {}
        // During recycling two cards may briefly advertise the same caption.
        _ => qs.slots.iter_mut().for_each(|slot| slot.equipped = false),
    }
}

extern "C" fn on_btn_editor(user: usize, _id: ConfigId) {
    with_mod(user, ViuiMod::toggle_editor);
}

extern "C" fn on_btn_vehicle(user: usize, _id: ConfigId) {
    with_mod(user, ViuiMod::toggle_vehicle_panel);
}

extern "C" fn on_btn_radio(user: usize, _id: ConfigId) {
    with_mod(user, ViuiMod::toggle_radio_panel);
}

extern "C" fn on_btn_weapon(user: usize, _id: ConfigId) {
    with_mod(user, ViuiMod::toggle_weapon_panel);
}

extern "C" fn on_btn_next_pack(user: usize, _id: ConfigId) {
    with_mod(user, ViuiMod::next_pack);
}

extern "C" fn on_action_editor(user: usize, _id: ActionId) {
    with_mod(user, ViuiMod::toggle_editor);
}

extern "C" fn on_action_vehicle(user: usize, _id: ActionId) {
    with_mod(user, ViuiMod::toggle_vehicle_panel);
}

extern "C" fn on_action_favorite_radio_song(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if let Ok(mut rt) = m.rt.lock()
            && rt.game_state.radio.current_song().is_some()
        {
            rt.game_state.queue_radio_cmd(RadioCommand::Library(radio_library::LibraryCommand::Favorite));
        }
    })
}

extern "C" fn on_action_radio(user: usize, _id: ActionId) {
    with_mod(user, ViuiMod::toggle_radio_panel);
}

extern "C" fn on_action_weapon(user: usize, _id: ActionId) {
    with_mod(user, ViuiMod::toggle_weapon_panel);
}

fn registration<T: serde::de::DeserializeOwned>(
    payload: &str, valid: fn(&T) -> bool,
) -> Option<T> {
    let text = (payload.len() <= MAX_EVENT_PAYLOAD_BYTES).then_some(payload)?;
    serde_json::from_str(text).ok().filter(valid)
}

fn on_evt_register_plugin(user: usize, _name: &str, payload: &str) {
    with_mod(user, |m| {
        let Some(reg) = registration(payload, PluginRegistration::is_valid) else {
            return;
        };
        if let Ok(mut rt) = m.rt.lock() {
            if let Some(dir) = &reg.packs_dir {
                rt.register_pack_dir(dir);
            }
            if !rt.plugins.plugins.iter().any(|p| p.id == reg.id) {
                m.host.log(
                    LogLevel::Info,
                    &format!("viui: plugin registered '{}' v{}", reg.name, reg.version),
                );
                rt.plugins.plugins.push(reg);
            }
        }
    });
}

fn on_evt_register_pack_dir(user: usize, _name: &str, payload: &str) {
    with_mod(user, |m| {
        let Some(reg) = registration(payload, PackDirRegistration::is_valid) else {
            return;
        };
        if let Ok(mut rt) = m.rt.lock()
            && rt.register_pack_dir(&reg.dir)
        {
            m.host.log(
                LogLevel::Info,
                &format!("viui: added plugin pack dir '{}' ({})", reg.dir, reg.plugin_id),
            );
        }
    });
}

fn init_plugin_bus(
    events: Events, user: usize, handles: &Mutex<Vec<Subscription>>, initial_focus: impl FnOnce() -> FocusState,
) -> bool {
    let topics: [(&str, EventFn); 5] = [
        (TOPIC_REGISTER_PLUGIN, on_evt_register_plugin),
        (TOPIC_REGISTER_PACK_DIR, on_evt_register_pack_dir),
        (TOPIC_REGISTER_PANEL, on_evt_register_panel),
        (TOPIC_STATE_QUERY, on_evt_state_query),
        (TOPIC_UNREGISTER_PANEL, on_evt_unregister_panel),
    ];
    let subscriptions: Vec<_> = topics
        .into_iter()
        .filter_map(|(topic, callback)| events.subscribe(topic, callback, user))
        .collect();
    let complete = subscriptions.len() == topics.len();
    *handles.lock().unwrap_or_else(|e| e.into_inner()) = subscriptions;
    if !complete {
        return false;
    }
    let ready = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": viui_sdk::VIUI_PROTOCOL_VERSION,
    });
    let ready_sent = events.emit(TOPIC_READY, &ready.to_string(), EVENT_EXCLUDE_SELF);
    events.emit(TOPIC_FOCUS_CHANGED, &initial_focus().payload(), EVENT_EXCLUDE_SELF) && ready_sent
}

fn on_evt_state_query(user: usize, _name: &str, payload: &str) {
    with_mod(user, |m| {
        if let Some(query) = StateQueryRequest::parse(payload)
            && let Ok(mut rt) = m.rt.lock()
        {
            if !rt.plugins.enqueue_query(query) {
                drop(rt);
                static LAST_OVERFLOW: Mutex<Option<Instant>> = Mutex::new(None);
                warn_throttled(&m.host, &LAST_OVERFLOW, "viui: state query limit reached (64 per frame)");
            }
        }
    });
}

fn on_evt_unregister_panel(user: usize, _name: &str, payload: &str) {
    with_mod(user, |m| {
        if let Some(request) = UnregisterPanelRequest::parse(payload)
            && let Ok(mut rt) = m.rt.lock()
            && rt.plugins.unregister(&request)
        {
            m.sync_panel_input(&mut rt);
        }
    });
}

fn on_evt_register_panel(user: usize, _name: &str, payload: &str) {
    with_mod(user, |m| {
        let Some(spec) = registration(payload, PanelSpec::is_valid) else {
            return;
        };
        if let Ok(mut rt) = m.rt.lock() {
            if rt.plugins.upsert_panel(spec) {
                m.sync_panel_input(&mut rt);
            }
        }
    });
}

fn with_live<R>(session: usize, f: impl FnOnce(&ViuiMod) -> Result<R, String>) -> Result<R, String> {
    let m = live_instance().filter(|m| m.session == session)
        .ok_or("viui instance not active")?;
    f(&m)
}

fn update_layout_element(elem: &mut layout::HudElementLayout, args: &[&str]) -> Result<(), String> {
    let number = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or("invalid number");
    let toggle = |s: &str| match s {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        _ => Err("expected on or off"),
    };
    let mut next = elem.clone();
    let options = match args {
        ["rect", x, y, w, h, rest @ ..] if elem.is_vital() => {
            let (x, y, w, h) = (number(x)?, number(y)?, number(w)?, number(h)?);
            if x < 0.0 || y < 0.0 || w <= 0.0 || h <= 0.0 || x + w > 1.0 || y + h > 1.0 {
                return Err("expected a normalized rectangle inside the screen".into());
            }
            next.editor_box = [x, y, w, h];
            next.offset_x = 0.0;
            next.offset_y = 0.0;
            rest
        }
        [ox, oy, rest @ ..] => {
            let limit = if elem.is_vital() { 0.95 } else { 0.65 };
            next.offset_x = number(ox)?.clamp(-limit, limit);
            next.offset_y = number(oy)?.clamp(-limit, limit);
            rest
        }
        _ => return Err("expected offsets or rect x y w h".into()),
    };
    if let Some(scale) = options.first() {
        next.scale = number(scale)?.clamp(0.45, 2.0);
    }
    if let Some(visible) = options.get(1) {
        next.visible = toggle(visible)?;
    }
    if let Some(background) = options.get(2) {
        next.show_background = match *background {
            "inherit" => None,
            s => Some(toggle(s)?),
        };
    }
    if options.len() > 3 {
        return Err("unexpected layout arguments".into());
    }
    *elem = next;
    Ok(())
}

fn keypad_probe_json(
    actions: Vec<String>,
    roots: serde_json::Value,
    movies: Vec<u32>,
) -> serde_json::Value {
    serde_json::json!({
        "active_action_count": actions.len(),
        "active_actions": actions,
        "scene_roots": roots,
        "scaleform_movies": movies.into_iter().map(|h| format!("{h:#010x}")).collect::<Vec<_>>(),
        "atm_candidate_hash": "0x81b00dfb",
    })
}

fn register_console_commands(host: &Host, session: usize) {
    let _ = host.register_command(
        "ui_back",
        "Activate the current custom Settings, PengVIn, Help or Save/Load Back legend.",
        "[]",
        move |_args| {
            with_live(session, |m| {
                let generation = transitions::generation();
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                Ok(m.ui_back(&mut rt, generation, None).to_owned())
            })
        },
    );
    let _ = host.register_command(
        "keypad_probe",
        "List active action hashes, scene roots and discovered Scaleform movies.",
        "[]",
        move |_args| with_live(session, |m| {
            let mem = m.host.memory();
            Ok(keypad_probe_json(
                m.hooks.dump_active_actions(mem),
                m.hooks.dump_scene_summary(mem),
                m.hooks.discovered_movies(),
            ).to_string())
        }),
    );
    let _ = host.register_command(
        "status",
        "Return JSON diagnostics for VIUI hooks, active pack, panels, vehicle, radio, and weapons.",
        "[]",
        move |_args| {
            with_live(session, |m| {
                let stats = m.hooks.stats();
                let prompts = m.hooks.inspect_prompts(m.host.memory());
                let native_wheel_active = m.hooks.is_native_wheel_active(m.host.memory());
                let movies: Vec<String> = m
                    .hooks
                    .discovered_movies()
                    .into_iter()
                    .map(|h| format!("{h:#010x}"))
                    .collect();
                let rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                let pack = rt.packs.active_pack();
                let v = &rt.game_state.vehicle;
                let r = &rt.game_state.radio;
                let w = &rt.game_state.weapons;
                let h = &rt.game_state.hud;
                let weapon_names: Vec<&str> =
                    w.weapons.iter().map(|e| e.name.as_str()).collect();
                let weapon_items: Vec<serde_json::Value> = w
                    .weapons
                    .iter()
                    .map(|e| {
                        serde_json::json!({
                            "hash": format!("{:#010x}", e.hash),
                            "name": e.name,
                            "ammo": e.ammo,
                            "is_tool": e.is_tool,
                        })
                    })
                    .collect();
                let loc_debug: serde_json::Map<String, serde_json::Value> = rt
                    .game_state
                    .weapon_loc_debug
                    .iter()
                    .map(|(hash, entries)| {
                        (format!("{hash:#010x}"), serde_json::json!(entries))
                    })
                    .collect();
                let mut payload = serde_json::json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "enabled": m.enabled.load(Ordering::Relaxed),
                    "surface_size": [rt.last_surface_size.0, rt.last_surface_size.1],
                    "active_pack": pack.manifest.id,
                    "active_pack_name": pack.manifest.name,
                    "pack_count": rt.packs.packs().len(),
                    "svg_atlas_icons": rt.svg_atlas.icon_count(),
                    "svg_atlas_radio_logos": rt.svg_atlas.radio_logo_count(),
                    "editor_open": rt.editor.open,
                    "vehicle_panel_open": rt.vehicle_panel.open,
                    "radio_panel_open": rt.radio_panel.open,
                    "weapon_panel_open": rt.weapon_panel.open,
                    "weapon_style": rt.weapon_panel.style().label(),
                    "replace_stock_wheel": rt.weapon_panel.replace_stock_wheel,
                    "modular_hud_enabled": rt.modular_hud.is_active(),
                    "modular_hud_mode": rt.modular_hud.mode.label(),
                    "hud_widget_backgrounds": pack.theme.hud_widget_backgrounds,
                    "wanted_style": pack.theme.wanted_style.label(),
                    "minimap_frame_style": pack.theme.minimap_frame.style.key(),
                    "pause_dashboard_enabled": rt.pause_dashboard.enabled,
                    "replace_esc_menu": rt.pause_dashboard.replace_stock,
                    "transitions": transitions::status(),
                    "hooks": {
                        "set_viewport_hooked": stats.set_viewport_hooked,
                        "map_vp_hooked": stats.map_vp_hooked,
                        "scene_tree_hooked": stats.scene_tree_hooked,
                        "scene_tree_calls": stats.scene_tree_calls,
                        "update_color_hooked": stats.update_color_hooked,
                        "page_hooks_installed": stats.page_hooks_installed,
                        "text_cache_size": stats.text_cache_size,
                        "pause_open": stats.pause_open,
                        "pause_root_active": stats.pause_root_active,
                        "alert_active": m.hooks.is_alert_active(),
                        "subpage_count": stats.subpage_count,
                        "attached_pages": m.hooks.attached_page_ids(),
                        "settings_open": stats.settings_open,
                        "replace_esc_menu": stats.replace_esc_menu,
                        "set_viewport_calls": stats.set_viewport_calls,
                        "set_viewport_modified": stats.set_viewport_modified,
                        "map_vp_calls": stats.map_vp_calls,
                        "map_vp_modified": stats.map_vp_modified,
                        "minimap_vp_calls": stats.minimap_vp_calls,
                        "minimap_vp_modified": stats.minimap_vp_modified,
                        "minimap_node": format!("{:#x}", stats.minimap_node),
                        "minimap_target": format!("{:#x}", stats.minimap_target),
                        "minimap_wrapper": format!("{:#x}", stats.minimap_wrapper),
                        "minimap_scene_idx": stats.minimap_scene_idx,
                        "hud_vitals_ptr": format!("{:#x}", stats.hud_vitals_ptr),
                        "hud_vitals_bars_ptr": format!("{:#x}", stats.hud_vitals_bars_ptr),
                        "hud_top_right_ptr": format!("{:#x}", stats.hud_top_right_ptr),
                        "hud_weapon_ammo_ptr": format!("{:#x}", stats.hud_weapon_ammo_ptr),
                        "hud_money_grid_ptr": format!("{:#x}", stats.hud_money_grid_ptr),
                        "hud_wanted_stars_ptr": format!("{:#x}", stats.hud_wanted_stars_ptr),
                        "hud_wanted_info_ptr": format!("{:#x}", stats.hud_wanted_info_ptr),
                        "hud_minimap_quad_ptr": format!("{:#x}", stats.hud_minimap_quad_ptr),
                        "hud_calls_ptr": format!("{:#x}", stats.hud_calls_ptr),
                        "hud_sms_count": stats.hud_sms_count,
                        "hud_nodes_modified": stats.hud_nodes_modified,
                        "activity_hud_suspended": rt.activity_hud_suspended,
                        "activity_hud_reason": rt.activity_hud_reason,
                        "radio_level_hooked": stats.radio_level_hooked,
                        "radio_level_calls": stats.radio_level_calls,
                        "radio_level_last_db": stats.radio_level_last_db,
                        "timecycle_hooked": stats.timecycle_hooked,
                        "timecycle_blocked": stats.timecycle_blocked,
                        "postfx_hooked": stats.postfx_hooked,
                        "postfx_blocked": stats.postfx_blocked,
                        "last_postfx_hash": format!("{:#010x}", stats.last_postfx_hash),
                        "recent_postfx": stats.recent_postfx.iter().map(|r| serde_json::json!({
                            "hash": format!("{:#010x}", r.hash),
                            "p2": format!("{:#x}", r.p2),
                            "strength": r.strength,
                            "blocked": r.blocked,
                        })).collect::<Vec<_>>(),
                        "wheel_timescale": m.hooks.read_timescale_debug(m.host.memory()).0,
                        "effective_timescale": m.hooks.read_timescale_debug(m.host.memory()).1,
                        "timescale_slots": m.hooks.read_timescale_slots_debug(m.host.memory()).0,
                        "script_timescale_locked": m.hooks.read_timescale_slots_debug(m.host.memory()).2,
                        "timecycle_script_idx": m.hooks.read_timecycle_debug(m.host.memory()).0,
                        "timecycle_trans_idx": m.hooks.read_timecycle_debug(m.host.memory()).1,
                        "timecycle_stack_mask": format!("{:#x}", m.hooks.read_timecycle_debug(m.host.memory()).2),
                        "last_minimap_rect": stats.last_minimap_rect,
                        "live_minimap_rect": stats.live_minimap_rect,
                        "live_minimap_expanded": stats.live_minimap_expanded,
                        "update_color_calls": stats.update_color_calls,
                        "update_color_tinted": stats.update_color_tinted,
                        "tracked_nodes": stats.tracked_nodes,
                        "last_settings_vp": stats.last_settings_vp,
                    },
                    "prompts": {
                        "tab_prompt_active": prompts.tab_prompt_active,
                        "trunk_prompt_active": prompts.trunk_prompt_active,
                        "wheel_prompt_active": prompts.wheel_prompt_active,
                        "native_wheel_active": native_wheel_active,
                        "drawn_count": prompts.drawn_count,
                        "drawn_entries": prompts.drawn_entries,
                        "active_cprompt_count": prompts.active_cprompt_count,
                        "active_cprompt_labels": prompts.active_cprompt_labels,
                    },
                    "hud_telemetry": {
                        "ready": h.ready,
                        "gameplay_active": h.gameplay_active,
                        "guards": {
                            "initial_loading": h.guard_initial_loading,
                            "loading": h.guard_loading,
                            "faded_out": h.guard_faded_out,
                            "cutscene": h.guard_cutscene,
                            "gameplay_cam": h.guard_gameplay_cam,
                        },
                        "is_sprinting": h.is_sprinting,
                        "show_vitals_dynamic": h.show_vitals_dynamic,
                        "vitals_reveal_reason": h.vitals_reveal_reason,
                        "show_stamina_bar": h.show_stamina_bar,
                        "show_money_dynamic": h.show_money_dynamic,
                        "show_weapon_dynamic": h.show_weapon_dynamic,
                        "health": h.health,
                        "max_health": h.max_health,
                        "armor": h.armor,
                        "stamina": h.stamina,
                        "max_stamina": h.max_stamina,
                        "focus_meter": h.focus_meter,
                        "focus_active": h.focus_active,
                        "cash": h.cash,
                        "bank": h.bank,
                        "active_weapon": h.active_weapon_name,
                        "active_ammo_total": h.active_ammo_total,
                        "active_max_clip": h.active_max_clip,
                        "wanted_level": h.wanted_level,
                        "max_wanted_level": h.max_wanted_level,
                        "wanted_score": h.wanted_score,
                        "wanted_evading": h.wanted_evading,
                        "wanted_witnesses": h.wanted_witnesses,
                        "wanted_pursuers": h.wanted_pursuers,
                    },
                    "discovered_movies": movies,
                    "vehicle": {
                        "in_vehicle": v.in_vehicle,
                        "engine_running": v.engine_running,
                        "headlight_state": v.headlight_state,
                        "hazards_on": v.hazards_on,
                        "doors_locked": v.doors_locked,
                        "is_convertible": v.is_convertible,
                    },
                    "radio_library": r.library_status(),
                    "radio": r.panel_status(rt.radio_panel.favorites().len()),
                    "weapons": {
                        "ready": w.ready,
                        "current_hash": format!("{:#010x}", w.current_hash),
                        "active_char_hash": format!("{:#010x}", w.active_char_hash),
                        "active_char_is_male": w.active_char_is_male,
                        "count": w.weapons.len(),
                        "stashed_weapons_count": w.stashed_weapons.len(),
                        "stashed_weapons": w.stashed_weapons.iter().take(12).map(|sw| serde_json::json!({
                            "hash": format!("{:#010x}", sw.hash),
                            "name": sw.name,
                            "from_veh_trunk": sw.from_veh_trunk,
                        })).collect::<Vec<_>>(),
                        "trunk_available": w.trunk_available,
                        "trunk_inv_id": w.trunk_inv_id,
                        "trunk_door_open": w.trunk_door_open,
                        "near_trunk": w.near_trunk,
                        "trunk_prompt_active": w.trunk_prompt_active,
                        "trunk_count": w.trunk_items.len().max(w.trunk_weapons.len()),
                        "trunk_items": w.trunk_items.iter().take(12).map(|it| serde_json::json!({
                            "hash": format!("{:#010x}", it.item_hash),
                            "name": it.name,
                            "qty": it.quantity,
                            "slot": format!("{:#x}", it.slot_id),
                            "weapon": it.is_weapon,
                        })).collect::<Vec<_>>(),
                        "last_trunk_debug": w.last_trunk_debug,
                        "inventory_items_count": w.inventory_items.len(),
                        "inventory_items": w.inventory_items.iter().take(12).map(|it| serde_json::json!({
                            "hash": format!("{:#010x}", it.item_hash),
                            "name": it.name,
                            "qty": it.quantity,
                            "equipped": it.is_equipped,
                        })).collect::<Vec<_>>(),
                        "names": weapon_names,
                        "items": weapon_items,
                        "loc_debug": loc_debug,
                    }
                });
                // Keep the large status macro below its expansion depth limit.
                payload["wheel_color_icons"] = rt.wheel_color_icons.into();
                payload["vehicle_menu_replace"] = rt.replace_stock_vehicle_menu.into();
                payload["quick_select_owner"] = m.hooks.quick_select_owner().name().into();
                payload["vehicle_menu_open"] = rt.vehicle_menu.is_some().into();
                payload["vehicle_menu_tab"] = rt.vehicle_menu.as_ref().map(|v| v.tab.name()).into();
                payload["vehicle_menu_page_hash"] = rt.vehicle_menu.as_ref().map(|v| format!("{:#010x}", v.page_hash)).into();
                payload["prewarm_pack_id"] = rt.prewarm.key.as_ref().map(|k| k.0.as_str()).into();
                payload["prewarm_done"] = rt.prewarm.done.into();
                payload["prewarm_total"] = rt.prewarm.assets.len().into();
                payload["prewarm_failed"] = rt.prewarm.failed.into();
                payload["prewarm_complete"] = rt.prewarm.complete().into();
                payload["curtain_active"] = transitions::curtain_active().into();
                payload["last_hud_vis"] = rt.last_hud_vis.into();
                payload["hud_bleed_during_menu_count"] = rt.hud_bleed_during_menu_count.into();
                let photo = m.hooks.photo_telemetry(m.host.memory());
                let help = m.hooks.help_snapshot();
                let hooks = &mut payload["hooks"];
                m.hooks.minimap_diagnostics(hooks, stats.live_minimap_expanded);
                hooks["game_subdrawer_active"] = m.hooks.is_pause_subdrawer_active().into();
                hooks["help_page_active"] = help.active.into();
                hooks["saveload_page_active"] = m.hooks.is_saveload_page_active().into();
                hooks["saveload_debug"] = serde_json::json!(m.hooks.saveload_debug_info());
                hooks["photo_page_active"] = photo.active.into();
                payload["custom_photo_enabled"] = rt.custom_photo.enabled.into();
                payload["photo_custom_active"] = m.hooks.is_photo_custom().into();
                payload["last_photo_dispatch"] = rt.last_photo_dispatch.clone().into();
                payload["custom_saveload_enabled"] = rt.custom_saveload.enabled.into();
                payload["alert_snapshot"] = serde_json::json!(&rt.alert);
                payload["alert_snapshot"]["primary_label"] = rt.alert.confirm_label.clone().into();
                payload["alert_snapshot"]["secondary_label"] = rt.alert.cancel_label.clone().into();
                payload["custom_alert_enabled"] = rt.custom_alert.enabled.into();
                payload["alert_custom_active"] = m.hooks.is_alert_custom().into();
                payload["alert_native_fallback"] = rt.alert_unresponsive_handle.is_some().into();
                payload["active_pack_dir"] = pack.dir.to_string_lossy().into_owned().into();
                payload["pack_ids"] = rt.packs.packs().iter().map(|p| p.manifest.id.as_str()).collect::<Vec<_>>().into();
                payload["hud_telemetry"]["show_health_dynamic"] = h.show_health_dynamic.into();
                payload["hud_telemetry"]["show_armor_dynamic"] = h.show_armor_dynamic.into();
                payload["hud_telemetry"]["show_focus_dynamic"] = h.show_focus_dynamic.into();
                payload["quick_select"] = serde_json::json!({
                    "open": rt.quick_select.open,
                    "tab": format!("{:?}", rt.quick_select.tab),
                    "selected_slot": rt.quick_select.selected_slot,
                    "center_title": rt.quick_select.center_title,
                    "slots": rt.quick_select.slots.iter().enumerate().map(|(i, s)| serde_json::json!({
                        "i": i,
                        "occupied": s.occupied,
                        "equipped": s.equipped,
                        "can_accept": s.can_accept,
                        "name": s.item_name,
                        "sublabel": s.sublabel,
                    })).collect::<Vec<_>>(),
                });
                payload["custom_help_enabled"] = rt.custom_help.enabled.into();
                payload["help_custom_active"] = m.hooks.is_help_custom().into();
                payload["custom_pengvin_enabled"] = rt.custom_pengvin.enabled.into();
                payload["pengvin_custom_active"] = m.hooks.is_pengvin_custom().into();
                payload["settings_open"] = m.hooks.is_settings_open().into();
                payload["settings_is_pengvin"] = m.hooks.settings_is_pengvin().into();
                let attached = m.hooks.saveload_current(&rt.saveload);
                payload["saveload_vm_attached"] = attached.into();
                payload["saveload_slot_count"] = if attached { rt.saveload.slot_count } else { 0 }.into();
                payload["saveload_snapshot"] = if attached {
                    serde_json::json!(&rt.saveload)
                } else {
                    serde_json::json!(SaveLoadSnapshot {
                        active: m.hooks.is_saveload_page_active(),
                        ..Default::default()
                    })
                };
                payload["help_snapshot"] = serde_json::json!({
                    "active": help.active,
                    "vm_attached": help.vm_attached,
                    "source_count": help.source_count,
                    "primary_count": help.primary_count,
                    "entry_count": help.entry_count,
                    "detail_count": help.detail_count,
                    "effective_detail_count": help.effective_detail_count,
                    "category_count": help.categories.len(),
                    "primary_index": help.primary_index,
                    "secondary_index": help.secondary_index,
                    "derived_index": help.derived_index,
                    "title_hash": help.title_hash,
                    "title": help.title,
                    "description_hash": help.description_hash,
                });
                payload["photo_snapshot"] = serde_json::json!({
                    "active": photo.active,
                    "ui_hidden": photo.ui_hidden,
                    "active_tab": photo.active_tab,
                    "tab_title": photo.tab_title,
                    "selected_row": photo.selected_row,
                    "description": photo.description,
                    "toast_visible": photo.toast_visible,
                    "row_count": photo.rows.len(),
                    "rows": photo.rows.iter().map(|row| serde_json::json!({
                        "label": row.label,
                        "value": row.value,
                        "kind": row.kind,
                        "selected": row.selected,
                        "disabled": row.disabled,
                        "has_meter": row.has_meter,
                        "meter_frac": row.meter_frac,
                    })).collect::<Vec<_>>(),
                    "prompt_labels": photo.prompts.iter().map(|prompt| &prompt.label).collect::<Vec<_>>(),
                });
                payload["photo_telemetry"] = serde_json::json!(photo);
                Ok(payload.to_string())
            })
        },
    );

    let _ = host.register_command(
        "editor",
        "Control VIUI Studio editor: open | close | toggle | layout | theme | packs",
        "[{\"name\":\"action\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let act = args.first().copied().unwrap_or("toggle");
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match act {
                    "open" => rt.editor.open = true,
                    "close" => rt.editor.close(),
                    "toggle" => {
                        rt.editor.toggle();
                    }
                    "layout" => {
                        rt.editor.open = true;
                        rt.editor.set_tab(EditorTab::Layout);
                    }
                    "theme" => {
                        rt.editor.open = true;
                        rt.editor.set_tab(EditorTab::Theme);
                    }
                    "packs" => {
                        rt.editor.open = true;
                        rt.editor.set_tab(EditorTab::Packs);
                    }
                    other => return Err(format!("unknown editor action: {other}")),
                }
                Ok(format!("editor_open={}", rt.editor.open))
            })
        },
    );

    let _ = host.register_command(
        "vehicle",
        "Control Interactive Vehicle Panel: open | close | toggle",
        "[{\"name\":\"action\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let act = args.first().copied().unwrap_or("toggle");
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match act {
                    "open" => rt.vehicle_panel.open = true,
                    "close" => rt.vehicle_panel.close(),
                    "toggle" => {
                        rt.vehicle_panel.toggle();
                    }
                    other => return Err(format!("unknown vehicle action: {other}")),
                }
                Ok(format!("vehicle_panel_open={}", rt.vehicle_panel.open))
            })
        },
    );

    let _ = host.register_command(
        "radio",
        "Control PC Radio Interface: open | close | toggle | on | off | prev | restart | pause | resume | toggle_pause | skip | next | seek <sec> | tune <idx> | pin <idx> | vol <0..1> | fav_song | play_song <id> | library",
        "[{\"name\":\"action\",\"type\":\"string\"},{\"name\":\"arg\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let act = args.first().copied().unwrap_or("toggle");
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match act {
                    "open" | "toggle" if m.hooks.quick_select_owner() == QuickSelectOwner::Vehicle => {
                        return Err("use stock tab controls during vehicle quick select".to_owned());
                    }
                    "open" => {
                        if !rt.radio_panel.open { rt.radio_panel.toggle(); }
                    }
                    "close" => rt.radio_panel.close(),
                    "toggle" => {
                        rt.radio_panel.toggle();
                    }
                    "library" => {
                        let r = &rt.game_state.radio;
                        let mut summary = r.library_status();
                        summary["current_track"] = serde_json::json!(r.current_song());
                        summary["favorites"] = serde_json::json!(r.library.favorites);
                        summary["playlists"] = serde_json::json!(r.library.playlists);
                        return Ok(summary.to_string());
                    }
                    "fav_song" | "play_song" => {
                        let cmd = if act == "fav_song" {
                            radio_library::LibraryCommand::Favorite
                        } else {
                            let id = args.get(1).filter(|id| id.len() <= 64).ok_or("expected song id")?;
                            radio_library::LibraryCommand::Song((*id).into())
                        };
                        if !rt.game_state.radio.accepts(&cmd) {
                            return Err("unavailable radio song".into());
                        }
                        rt.game_state.queue_radio_cmd(RadioCommand::Library(cmd));
                    }
                    "on" => rt.game_state.queue_radio_cmd(RadioCommand::TurnOn),
                    "off" => rt.game_state.queue_radio_cmd(RadioCommand::TurnOff),
                    "prev" | "back" => rt.game_state.queue_radio_cmd(RadioCommand::PrevTrack),
                    "pause" => rt.game_state.queue_radio_cmd(RadioCommand::SetPaused(true)),
                    "resume" | "play" => rt.game_state.queue_radio_cmd(RadioCommand::SetPaused(false)),
                    "toggle_pause" => rt.game_state.queue_radio_cmd(RadioCommand::TogglePause),
                    "skip" | "next" => rt.game_state.queue_radio_cmd(RadioCommand::SkipTrack),
                    "restart" => rt.game_state.queue_radio_cmd(RadioCommand::RestartTrack),
                    "seek" => {
                        let sec: f32 = args
                            .get(1)
                            .and_then(|s| s.parse().ok())
                            .ok_or("usage: radio seek <seconds>")?;
                        rt.game_state.queue_radio_cmd(RadioCommand::SeekTrack(sec));
                    }
                    "tune" => {
                        let idx: usize = args
                            .get(1)
                            .and_then(|s| s.parse().ok())
                            .ok_or("usage: radio tune <idx>")?;
                        let (st_index, st_hash) = rt
                            .game_state
                            .radio
                            .stations
                            .get(idx)
                            .map(|s| (s.index, s.hash))
                            .ok_or("station index out of range")?;
                        rt.game_state.queue_radio_cmd(RadioCommand::TuneStation {
                            index: Some(st_index),
                            hash: st_hash,
                        });
                    }
                    "pin" => {
                        let idx: usize = args
                            .get(1)
                            .and_then(|s| s.parse().ok())
                            .ok_or("usage: radio pin <idx>")?;
                        let hash = rt
                            .game_state
                            .radio
                            .stations
                            .get(idx)
                            .map(|s| s.hash)
                            .ok_or("station index out of range")?;
                        let pinned = rt.radio_panel.toggle_favorite(hash);
                        return Ok(format!("pinned={pinned} hash={hash:#010x}"));
                    }
                    "vol" => {
                        let v: f32 = args
                            .get(1)
                            .and_then(|s| s.parse().ok())
                            .ok_or("usage: radio vol <0..1>")?;
                        rt.game_state.queue_radio_cmd(RadioCommand::SetVolume(v));
                    }
                    other => return Err(format!("unknown radio action: {other}")),
                }
                Ok(format!("radio_panel_open={}", rt.radio_panel.open))
            })
        },
    );

    let _ = host.register_command(
        "radio_logos",
        "Inspect or clear cached native station logos",
        r#"[{"name":"action","type":"choice","values":["status","clear"]}]"#,
        move |args| with_live(session, |m| {
            let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
            let RuntimeState { radio_logos, svg_atlas, .. } = &mut *rt;
            radio_logos.command(&m.host, svg_atlas, args.first().copied().unwrap_or("status"))
        }),
    );

    let _ = host.register_command(
        "vehicle_menu",
        "In-vehicle quick select display mode",
        r#"[{"name":"mode","type":"choice","values":["custom","native","status","diag"]}]"#,
        move |args| {
            with_live(session, |m| {
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match args.first().copied().unwrap_or("status") {
                    "custom" => rt.replace_stock_vehicle_menu = true,
                    "native" => {
                        rt.replace_stock_vehicle_menu = false;
                        rt.vehicle_input.cancel("native_mode");
                        if rt.vehicle_menu.take().is_some() { rt.input.clear_edges(); }
                        if m.hooks.quick_select_owner() == QuickSelectOwner::Vehicle {
                            m.hooks.set_quick_select_owner(QuickSelectOwner::Native);
                        }
                    }
                    "diag" => {
                        let mut diag = m.hooks.vehicle_menu_diag(m.host.memory());
                        diag["trace"] = serde_json::json!(&rt.vehicle_input.trace);
                        return Ok(diag.to_string());
                    }
                    "status" => {}
                    _ => return Err("usage: vehicle_menu custom | native | status | diag".to_owned()),
                }
                Ok(serde_json::json!({
                    "vehicle_menu_replace": rt.replace_stock_vehicle_menu,
                    "quick_select_owner": m.hooks.quick_select_owner().name(),
                    "qs_children_recently_visible": m.hooks.quick_select_children_recently_visible(120),
                    "raw_qs_page": m.hooks.read_quick_select_header(m.host.memory()).map(|h| format!("{h:#010x}")),
                })
                .to_string())
            })
        },
    );

    let _ = host.register_command(
        "weapon",
        "Control Custom Weapon Wheel / Hotbar: open | close | toggle | wheel | hotbar | slot <0..9> | next | prev",
        "[{\"name\":\"action\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let act = args.first().copied().unwrap_or("toggle");
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match act {
                    "open" => rt.weapon_panel.open = true,
                    "close" => rt.weapon_panel.close(),
                    "toggle" => {
                        rt.weapon_panel.toggle();
                    }
                    "stock" => {
                        rt.weapon_panel.replace_stock_wheel = false;
                        rt.weapon_panel.close();
                    }
                    "custom" => {
                        rt.weapon_panel.replace_stock_wheel = true;
                    }
                    "wheel" => {
                        rt.weapon_panel.set_style(WeaponStyle::RadialWheel);
                        rt.weapon_panel.open = true;
                    }
                    "hotbar" => {
                        rt.weapon_panel.set_style(WeaponStyle::Hotbar);
                        rt.weapon_panel.open = true;
                    }
                    "slot" => {
                        let idx: usize = args
                            .get(1)
                            .and_then(|s| s.parse().ok())
                            .ok_or("usage: weapon slot <0..9>")?;
                        let cmd = rt
                            .weapon_panel
                            .select_slot(&rt.game_state.weapons, idx)
                            .ok_or("weapon slot out of range")?;
                        rt.game_state.queue_weapon_cmd(cmd);
                    }
                    "next" => {
                        if let Some(cmd) = rt.weapon_panel.cycle(&rt.game_state.weapons, 1) {
                            rt.game_state.queue_weapon_cmd(cmd);
                        }
                    }
                    "prev" => {
                        if let Some(cmd) = rt.weapon_panel.cycle(&rt.game_state.weapons, -1) {
                            rt.game_state.queue_weapon_cmd(cmd);
                        }
                    }
                    "icons" => {
                        let mode = args.get(1).copied().unwrap_or("toggle");
                        rt.wheel_color_icons = match mode {
                            "mono" | "silhouette" => false,
                            "color" | "native" => true,
                            "toggle" => !rt.wheel_color_icons,
                            _ => return Err("usage: weapon icons <mono|color|toggle>".into()),
                        };
                        return Ok(format!("wheel_color_icons={}", rt.wheel_color_icons));
                    }
                    other => return Err(format!("unknown weapon action: {other}")),
                }
                Ok(format!(
                    "weapon_panel_open={} style={}",
                    rt.weapon_panel.open,
                    rt.weapon_panel.style().label()
                ))
            })
        },
    );

    let _ = host.register_command(
        "help",
        "Help menu: custom | stock | toggle | dump_tags",
        "[{\"name\":\"action\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| match args.first().copied().unwrap_or("dump_tags") {
                "dump_tags" => Ok(m.hooks.help_dump_tags(m.host.memory()).to_string()),
                mode @ ("custom" | "stock" | "toggle") => {
                    let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                    rt.custom_help.enabled = match mode {
                        "toggle" => !rt.custom_help.enabled,
                        _ => mode == "custom",
                    };
                    m.sync_submenu_hooks(&rt.luau, rt.custom_help.enabled, rt.custom_saveload.enabled, rt.custom_photo.enabled);
                    Ok(format!("custom_help_enabled={}", rt.custom_help.enabled))
                }
                other => Err(format!("unknown help action '{other}'")),
            })
        },
    );

    let _ = host.register_command(
        "pengvin",
        "PengVIn menu: custom | stock | toggle",
        "[{\"name\":\"action\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                if !m.host.capabilities().pengvin_settings {
                    return Err("host settings unavailable".into());
                }
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match args.first().copied().unwrap_or("toggle") {
                    mode @ ("custom" | "stock" | "toggle") => {
                        rt.custom_pengvin.enabled = match mode {
                            "toggle" => !rt.custom_pengvin.enabled,
                            _ => mode == "custom",
                        };
                        if !rt.custom_pengvin.enabled { rt.interrupt_settings(&m.host); }
                        rt.pending_custom_pengvin_sync = true;
                        Ok(format!("custom_pengvin_enabled={}", rt.custom_pengvin.enabled))
                    }
                    other => Err(format!("unknown pengvin action '{other}'")),
                }
            })
        },
    );

    let _ = host.register_command(
        "pause",
        "Control Full Custom ESC Menu: diag | diag-tree | on | off | replace | dock | nav <map|game|save|load|new|help|photo|settings|pengvin|exit>",
        "[{\"name\":\"action\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let act = args.first().copied().unwrap_or("on");
                if act == "diag" {
                    let generation = transitions::generation();
                    let mut diag = m.hooks.pause_diag(m.host.memory());
                    let rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                    let mode = rt.input.active_mode();
                    diag["input_mode"] = serde_json::json!(mode);
                    diag["cursor_captured"] = m.focus_state(&rt, mode).cursor_captured.into();
                    diag["last_custom_renderer"] = rt.last_custom_renderer
                        .filter(|(g, _)| *g == generation).map(|(_, name)| name).into();
                    if generation != transitions::generation() {
                        return Err("pause generation changed during snapshot".to_owned());
                    }
                    return Ok(diag.to_string());
                }
                if act == "diag-tree" {
                    let tree = m.hooks.pause_tree_diag(m.host.memory());
                    let data_dir = m.host.paths().data_dir.clone();
                    let _ = std::fs::create_dir_all(&data_dir);
                    let out_path = data_dir.join("pause_tree.json");
                    let tmp_path = data_dir.join("pause_tree.json.tmp");
                    let body = tree.to_string();
                    let body_len = body.len();
                    std::fs::write(&tmp_path, body.as_bytes())
                        .and_then(|_| std::fs::rename(&tmp_path, &out_path))
                        .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
                    let scene_summaries: Vec<serde_json::Value> = tree["scenes"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .map(|s| {
                                    serde_json::json!({
                                        "ptr": s["ptr"],
                                        "node_count": s["node_count"],
                                        "nodes": s["nodes"].as_array().map_or(0, Vec::len),
                                        "texts": s["texts"].as_array().map_or(0, Vec::len),
                                        "recyclers": s["recyclers"].as_array().map_or(0, Vec::len),
                                        "accepts": s["accepts"].as_array().map_or(0, Vec::len),
                                        "focus": s["focus_controllers"].as_array().map_or(0, Vec::len),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    return Ok(serde_json::json!({
                        "path": out_path.display().to_string(),
                        "bytes": body_len,
                        "manager_ok": tree["manager_ok"],
                        "pause_page_ptr": tree["pause_page_ptr"],
                        "provider": tree["provider"],
                        "scenes": scene_summaries,
                        "failures": tree["failures"],
                        "truncated": tree["truncated"],
                    })
                    .to_string());
                }
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match act {
                    "on" => rt.pause_dashboard.enabled = true,
                    "off" => rt.pause_dashboard.enabled = false,
                    "replace" => rt.pause_dashboard.replace_stock = true,
                    "dock" => rt.pause_dashboard.replace_stock = false,
                    "preview" => rt.pause_dashboard.force_preview = true,
                    "unpreview" => rt.pause_dashboard.force_preview = false,
                    "nav" => {
                        let target = match args.get(1).copied().unwrap_or("") {
                            "map" => PauseNavTarget::Map,
                            "game" => PauseNavTarget::Game,
                            "save" => PauseNavTarget::SaveGame,
                            "load" => PauseNavTarget::LoadGame,
                            "new" => PauseNavTarget::NewGame,
                            "help" => PauseNavTarget::Help,
                            "photo" => PauseNavTarget::PhotoStudio,
                            "settings" => PauseNavTarget::Settings,
                            "pengvin" => PauseNavTarget::Pengvin,
                            "exit" => PauseNavTarget::ExitGame,
                            other => return Err(format!("unknown pause nav '{other}'")),
                        };
                        rt.pending_game_target = None;
                        rt.pending_pause = Some(Request::menu(PauseAction::Navigate(target)));
                        return Ok(format!("queued pause nav {target:?}"));
                    }
                    "game_row" => {
                        let action = match args.get(1).copied().unwrap_or("") {
                            "save" => "save",
                            "load" => "load",
                            "new" => "new",
                            other => return Err(format!("unknown game_row '{other}'")),
                        };
                        let rows = m.hooks.snapshot_pause_rows(m.host.memory());
                        let Some(row) = rows
                            .iter()
                            .find(|r| r.game_action.as_deref() == Some(action))
                            .cloned()
                        else {
                            return Err(format!("game_row '{action}' not found in pause rows"));
                        };
                        rt.live_pause_rows = rows;
                        rt.pending_pause = Some(Request::menu(PauseAction::Row {
                            row,
                            from_game: true,
                        }));
                        return Ok(format!("queued game_row '{action}'"));
                    }
                    other => return Err(format!("unknown pause action: {other}")),
                }
                if matches!(act, "on" | "off" | "replace" | "dock") {
                    m.sync_pause_mode(&mut rt);
                }
                Ok(format!(
                    "pause_dashboard enabled={} replace_stock={}",
                    rt.pause_dashboard.enabled, rt.pause_dashboard.replace_stock
                ))
            })
        },
    );

    let _ = host.register_command(
        "settings",
        "Control Custom Settings Menu: custom | stock | on | off | tab <0..7> | dump",
        "[{\"name\":\"action\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let act = args.first().copied().unwrap_or("custom");
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match act {
                    "custom" => {
                        rt.custom_settings.enabled = true;
                        m.hooks.set_custom_settings_mode(true, m.host.memory());
                        return Ok("custom_settings=true".into());
                    }
                    "stock" => {
                        rt.custom_settings.enabled = false;
                        rt.interrupt_settings(&m.host);
                        m.hooks.set_custom_settings_mode(false, m.host.memory());
                        return Ok("custom_settings=false".into());
                    }
                    "dump" => {
                        let live_row_vals =
                            m.hooks.read_settings_live_row_values(m.host.memory());
                        let snap = if m.hooks.settings_is_pengvin() {
                            &rt.custom_pengvin.snapshot
                        } else {
                            &rt.custom_settings.snapshot
                        };
                        let json = serde_json::json!({
                            "enabled": rt.custom_settings.enabled,
                            "custom_pengvin_enabled": rt.custom_pengvin.enabled,
                            "vm_ptr": format!("{:#x}", snap.vm_ptr),
                            "active_tab": snap.active_tab,
                            "is_pengvin": snap.is_pengvin,
                            "live_row_vals_count": live_row_vals.len(),
                            "live_row_vals": live_row_vals,
                            "tabs": snap.tabs.iter().map(|t| serde_json::json!({
                                "idx": t.index,
                                "id": format!("{:#010x}", t.id),
                                "title_key": t.title_key, "secondary_key": t.secondary_key,
                                "layout_key": t.layout_key, "selected": t.selected,
                                "label": t.label,
                            })).collect::<Vec<_>>(),
                            "section_count": snap.sections.len(),
                            "total_items": snap.total_items(),
                            "sample_items": snap.sections.iter().flat_map(|s| s.items.iter()).take(10).map(|it| serde_json::json!({
                                "title": it.title,
                                "tpl": format!("{:#010x}", it.template_hash),
                                "state": it.state,
                                "raw": it.raw_fields,
                                "value_label": it.display_value,
                                "option_count": it.option_count,
                                "kind": format!("{:?}", it.kind),
                            })).collect::<Vec<_>>(),
                        });
                        return Ok(json.to_string());
                    }
                    "on" => {
                        rt.settings_sidebar.enabled = true;
                        m.hooks.set_settings_sidebar(true, m.host.memory());
                    }
                    "off" => {
                        rt.settings_sidebar.enabled = false;
                        m.hooks.set_settings_sidebar(false, m.host.memory());
                    }
                    "tab" => {
                        let idx: usize = args
                            .get(1)
                            .and_then(|s| s.parse().ok())
                            .ok_or("usage: settings tab <0..7>")?;
                        rt.pending_settings_tab = Some(idx);
                        return Ok(format!("queued settings tab {idx}"));
                    }
                    other => return Err(format!("unknown settings action: {other}")),
                }
                Ok(format!("settings_sidebar={}", rt.settings_sidebar.enabled))
            })
        },
    );

    let _ = host.register_command(
        "pack",
        "Switch, save, or reload theme packs: <pack-id> | next | save | reload",
        "[{\"name\":\"arg\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let arg = args.first().copied().unwrap_or("next");
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match arg {
                    "next" => {
                        rt.packs.select_next_pack();
                        rt.pending_pack_sync = true;
                        rt.pending_theme_broadcast = true;
                    }
                    "save" => {
                        let dir = rt.packs.save_active_pack()?;
                        return Ok(format!("saved {}", dir.display()));
                    }
                    "reload" => {
                        rt.packs.reload_all();
                        rt.pending_pack_sync = true;
                        rt.pending_theme_broadcast = true;
                    }
                    id => {
                        let idx = rt
                            .packs
                            .packs()
                            .iter()
                            .position(|p| p.manifest.id == id)
                            .ok_or_else(|| format!("pack '{id}' not found"))?;
                        rt.packs.select_pack(idx);
                        rt.pending_pack_sync = true;
                        rt.pending_theme_broadcast = true;
                    }
                }
                Ok(format!("active_pack={}", rt.packs.active_pack().manifest.id))
            })
        },
    );

    let _ = host.register_command(
        "layout",
        "<id> <offset_x> <offset_y> [scale visible background] | <bar> rect <x> <y> <w> <h> [scale visible background] | reset (normalized, on/off, background may inherit)",
        "[{\"name\":\"id\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                if args.first().copied() == Some("reset") {
                    rt.packs.active_pack_mut().layout.reset_all();
                    rt.pending_pack_sync = true;
                    return Ok("layout reset".into());
                }
                let id = *args.first().ok_or("missing layout element")?;
                let pack = rt.packs.active_pack_mut();
                let elem = pack.layout.elements.iter_mut().find(|e| e.id == id)
                    .ok_or_else(|| format!("element '{id}' not found"))?;
                update_layout_element(elem, &args[1..])?;
                let response = format!(
                    "layout {id}: offset=({:.3},{:.3}) scale={:.2} visible={} background={} box={:?}",
                    elem.offset_x, elem.offset_y, elem.scale, elem.visible,
                    elem.effective_background(pack.theme.hud_widget_backgrounds), elem.editor_box,
                );
                rt.pending_pack_sync = true;
                Ok(response)
            })
        },
    );

    let _ = host.register_command(
        "pointer",
        "Inject pointer position and optional action: <x> <y> [click|wheel_up|wheel_down]",
        "[{\"name\":\"x\",\"type\":\"number\"},{\"name\":\"y\",\"type\":\"number\"}]",
        move |args| {
            with_live(session, |m| {
                let x: f32 = args.first().and_then(|s| s.parse().ok()).ok_or("missing x")?;
                let y: f32 = args.get(1).and_then(|s| s.parse().ok()).ok_or("missing y")?;
                let opt = args.get(2).copied().unwrap_or("");
                let click = opt == "click";
                let wheel = match opt {
                    "wheel_up" => 1,
                    "wheel_down" => -1,
                    _ => 0,
                };
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                rt.input.inject_pointer(x, y, click);
                if wheel != 0 {
                    rt.input.inject_wheel(wheel);
                }
                Ok(format!("pointer=({x:.1},{y:.1}) click={click} wheel={wheel}"))
            })
        },
    );

    let _ = host.register_command(
        "photo",
        "Photo Studio custom on|off, tab <idx>, row <idx>, step <row> <delta>, set <row> <frac>, activate <row>, diag",
        r#"[{"name":"action","type":"string"},{"name":"value","type":"string"},{"name":"amount","type":"string"}]"#,
        move |args| with_live(session, |m| {
            let op = args.first().copied().unwrap_or("");
            let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
            if op == "diag" {
                return Ok(m.hooks.photo_diag(m.host.memory()).to_string());
            }
            if op == "custom" {
                let enabled = match args.get(1).copied() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err("expected custom on|off".into()),
                };
                m.set_custom_photo(&mut rt, enabled);
                return Ok(format!("custom_photo={enabled}"));
            }
            let row = args.get(1).and_then(|v| v.parse::<u32>().ok()).ok_or("expected index")?;
            let amount = args.get(2).copied().unwrap_or("");
            let action = match op {
                "tab" => LuauAction::PhotoSelectTab(row),
                "row" => LuauAction::PhotoSelectRow(row),
                "step" => LuauAction::PhotoStep { row, delta: amount.parse::<i32>().ok()
                    .filter(|d| *d != 0).ok_or("expected nonzero delta")? },
                "set" => LuauAction::PhotoSetFrac { row, frac: amount.parse::<f32>().ok()
                    .filter(|f| f.is_finite()).ok_or("expected finite fraction")? },
                "activate" => LuauAction::PhotoActivateRow(row),
                _ => return Err("unknown photo command".into()),
            };
            let photo = m.hooks.photo_telemetry(m.host.memory());
            if !photo.active || photo.ui_hidden || m.hooks.photo_controls_blocked() || rt.editor.open {
                return Err("photo controls unavailable".into());
            }
            if !(if op == "tab" { row < photo.tab_count } else {
                photo.rows.iter().any(|r| r.index == row && !r.disabled)
            }) {
                return Err("invalid or disabled index".into());
            }
            rt.photo_actions.push((photo.active_tab, action));
            Ok(format!("queued photo {op} {row}"))
        }),
    );

    let _ = host.register_command(
        "saveload",
        "Save/Load: custom on|off or <save|load|delete|select> <slot_or_display_index>",
        "[{\"name\":\"action\",\"type\":\"string\"},{\"name\":\"value\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let op = args.first().copied().unwrap_or("");
                if op == "custom" {
                    let enabled = match args.get(1).copied() {
                        Some("on") => true,
                        Some("off") => false,
                        _ => return Err("expected custom on|off".into()),
                    };
                    let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                    m.set_custom_saveload(&mut rt, enabled);
                    return Ok(format!("custom_saveload={enabled}"));
                }
                let idx: u32 = args
                    .get(1)
                    .and_then(|s| s.parse().ok())
                    .ok_or("missing slot/index")?;
                let action = match op {
                    "select" => LuauAction::SaveLoadSelect(idx),
                    "save" | "load" | "confirm" => LuauAction::SaveLoadConfirm(idx),
                    "delete" => LuauAction::SaveLoadDelete(idx),
                    other => return Err(format!("unknown saveload action '{other}'")),
                };
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                if !m.hooks.saveload_current(&rt.saveload) {
                    return Err("saveload page not active".to_owned());
                }
                if !m.hooks.is_saveload_custom() || m.hooks.saveload_covered()
                    || rt.alert.active || rt.editor.open || rt.custom_saveload.has_confirm()
                    || rt.pending_saveload.is_some()
                {
                    return Err("saveload page busy or inactive".into());
                }
                let RuntimeState { custom_saveload, saveload, pending_saveload, .. } = &mut *rt;
                *pending_saveload = request_saveload_action(custom_saveload, saveload, action);
                if custom_saveload.has_confirm() {
                    return Ok(format!("awaiting delete confirmation for slot {idx}"));
                }
                if pending_saveload.is_none() {
                    return Err("invalid or unavailable slot".into());
                }
                Ok(format!("queued saveload {op} {idx}"))
            })
        },
    );

    let _ = host.register_command(
        "alert",
        "Alert modal: custom | stock | toggle | confirm | cancel",
        "[{\"name\":\"action\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                let confirm = match args.first().copied().unwrap_or("") {
                    mode @ ("custom" | "stock" | "toggle") => {
                        rt.custom_alert.enabled = match mode {
                            "toggle" => !rt.custom_alert.enabled,
                            _ => mode == "custom",
                        };
                        return Ok(format!("custom_alert_enabled={}", rt.custom_alert.enabled));
                    }
                    "confirm" | "yes" | "accept" => true,
                    "cancel" | "no" | "back" => false,
                    other => return Err(format!("unknown alert action '{other}'")),
                };
                if !rt.alert.active {
                    return Err("no active alert".to_owned());
                }
                let handle = rt.alert.handle;
                if !rt.alert.can_respond(confirm) || rt.alert_unresponsive_handle == Some(handle)
                    || rt.editor.open || rt.alert_respond_deadline.is_some() || rt.pending_alert_respond.is_some()
                {
                    return Err("alert response unavailable".to_owned());
                }
                rt.pending_alert_respond = Some((handle, confirm));
                Ok(format!("queued alert confirm={confirm} handle={handle:?}"))
            })
        },
    );

    let _ = host.register_command(
        "key",
        "Tap 0-9/numpad0-9/backspace/esc/enter/arrows/q/e/f/g/space/lshift/w/r. Digits, numpad digits, backspace, tab/w/a/s/d/f/x/esc/enter/e/arrows also support _down/_up.",
        "[{\"name\":\"key\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let name = args.first().copied().unwrap_or("");
                // Host injection runs *after* mod capture. Offer keypad taps and
                // holds to the physical edge handler before falling back to the title.
                if let Some((vk, down)) = diagnostic_hold(name) {
                    if vk == VK_ESCAPE {
                        let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                        let ok = if down {
                            m.diagnostic_escape(&mut rt, true)
                        } else {
                            let local = matches!(rt.diagnostic_escape_held, None | Some(BackIntent::Confirmation));
                            let released = local || m.host.input().inject_key(vk, false);
                            if released { rt.diagnostic_escape_held = None; }
                            released
                        };
                        return Ok(format!("injected {name} ok={ok}"));
                    }
                    let taken = if keypad_input::mapped(vk) {
                        let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                        m.keypad_key(&mut rt, vk, down, 0, true)
                    } else { false };
                    let ok = taken || m.host.input().inject_key(vk, down);
                    return Ok(format!("injected {name} ok={ok}"));
                }
                let vk = match name {
                    // Console-only diagnostic test-harness aliases (dev.console_socket=true).
                    "esc" | "escape" => VK_ESCAPE,
                    "enter" | "return" => VK_RETURN,
                    "up" => VK_UP,
                    "down" => VK_DOWN,
                    "left" => VK_LEFT,
                    "right" => VK_RIGHT,
                    "q" => VK_Q,
                    "e" => VK_E,
                    "f" => VK_F,
                    "g" => 0x47,
                    "space" => VK_SPACE,
                    "lshift" => VK_LSHIFT,
                    "w" => 0x57,
                    "r" => VK_R,
                    other => keypad_input::diagnostic_vk(other)
                        .ok_or_else(|| format!("unsupported key '{other}'"))?,
                };
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                let free = m.keypad_free(&rt);
                let (consumed, enqueued) = rt.keypad.key_with_result(vk, true, 0, free, true);
                if consumed {
                    rt.keypad.key(vk, false, 0, free, true);
                    if enqueued {
                        return Ok(format!("injected vk={vk:#04x} ok=true"));
                    }
                    return Err(format!("keypad queue full for vk={vk:#04x}"));
                }
                if vk == VK_ESCAPE {
                    let ok = m.diagnostic_escape(&mut rt, false);
                    return Ok(format!("injected vk={vk:#04x} ok={ok}"));
                }
                let send = |m: &ViuiMod, key, down| m.host.input().inject_key(key, down);
                let ok = press_key(&mut rt.pending_key_release, vk, |key, down| send(m, key, down));
                if ok { rt.diagnostic_key = Some(send); }
                Ok(format!("injected vk={vk:#04x} ok={ok}"))
            })
        },
    );

    let _ = host.register_command(
        "veh",
        "Vehicle action: engine[_on|_off] | lights [0..3] | hazards | locks | hood | trunk | fl | fr | rl | rr | door_open/door_shut 0..5 | close_all | roof[_lower|_raise] | window_down/window_up 0..3 | windows_down",
        r#"[{"name":"cmd","type":"string"},{"name":"arg","type":"string"}]"#,
        move |args| {
            with_live(session, |m| {
                let name = args.first().copied().unwrap_or("");
                let arg = args.get(1).map(|s| s.parse::<u32>()).transpose()
                    .map_err(|_| "expected unsigned vehicle argument".to_owned())?;
                let cmd = VehicleCommand::parse(name, arg)
                    .filter(|_| args.len() <= 2)
                    .ok_or_else(|| format!("invalid vehicle command or arguments for '{name}'"))?;
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                if !rt.game_state.vehicle.in_vehicle || !rt.game_state.queue_vehicle_cmd(cmd) {
                    return Err("no vehicle or vehicle queue full".to_owned());
                }
                Ok(format!("queued {cmd:?}"))
            })
        },
    );

    let _ = host.register_command(
        "hud",
        "Control HUD: dynamic | always | off | on | toggle | bg_on | bg_off | bg_toggle | wanted <style> | minimap_frame <none|clean|brackets|double_bevel|neon_glow|vignette_mask>",
        "[{\"name\":\"action\",\"type\":\"string\"},{\"name\":\"arg\",\"type\":\"string\"}]",
        move |args| {
            with_live(session, |m| {
                let act = args.first().copied().unwrap_or("toggle");
                let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                match act {
                    "dynamic" | "on" => rt.modular_hud.mode = HudDisplayMode::Dynamic,
                    "always" => rt.modular_hud.mode = HudDisplayMode::AlwaysOn,
                    "off" => rt.modular_hud.mode = HudDisplayMode::Off,
                    "toggle" => rt.modular_hud.mode = rt.modular_hud.mode.next(),
                    "bg_on" => {
                        let pack = rt.packs.active_pack_mut();
                        pack.theme.hud_widget_backgrounds = true;
                        pack.layout.set_all_backgrounds(true);
                        rt.pending_pack_sync = true;
                    }
                    "bg_off" => {
                        let pack = rt.packs.active_pack_mut();
                        pack.theme.hud_widget_backgrounds = false;
                        pack.layout.set_all_backgrounds(false);
                        rt.pending_pack_sync = true;
                    }
                    "bg_toggle" => {
                        let next = !rt.packs.active_pack().theme.hud_widget_backgrounds;
                        let pack = rt.packs.active_pack_mut();
                        pack.theme.hud_widget_backgrounds = next;
                        pack.layout.clear_hud_background_overrides();
                        rt.pending_pack_sync = true;
                    }
                    "wanted" => {
                        let style = match args.get(1).copied().unwrap_or("stars") {
                            "stars" => theme::WantedIconStyle::Stars,
                            "diamonds" => theme::WantedIconStyle::Diamonds,
                            "chevrons" => theme::WantedIconStyle::Chevrons,
                            "bars" => theme::WantedIconStyle::Bars,
                            "badges" => theme::WantedIconStyle::Badges,
                            "vanilla" => theme::WantedIconStyle::Vanilla,
                            other => return Err(format!("unknown wanted style: {other}")),
                        };
                        rt.packs.active_pack_mut().theme.wanted_style = style;
                        rt.pending_pack_sync = true;
                    }
                    "minimap_frame" => {
                        let key = args.get(1).copied().ok_or("missing minimap frame style")?;
                        let style = theme::MinimapFrameStyle::ALL
                            .into_iter()
                            .find(|s| s.key() == key)
                            .ok_or_else(|| format!("unknown minimap frame style: {key}"))?;
                        rt.packs.active_pack_mut().theme.minimap_frame.style = style;
                        rt.pending_pack_sync = true;
                    }
                    other => return Err(format!("unknown hud action: {other}")),
                }
                Ok(format!(
                    "modular_hud_mode={} hud_bg={} wanted_style={} minimap_frame_style={}",
                    rt.modular_hud.mode.label(),
                    rt.packs.active_pack().theme.hud_widget_backgrounds,
                    rt.packs.active_pack().theme.wanted_style.label(),
                    rt.packs.active_pack().theme.minimap_frame.style.key()
                ))
            })
        },
    );

    let _ = host.register_command(
        "hud_tree",
        "Dump live fwui scenes and HUD scene nodes containing fwuiMinimap as JSON: [scene_idx]",
        "[{\"name\":\"scene_idx\",\"type\":\"number\"}]",
        move |args| {
            let filter = args.first().and_then(|s| s.parse::<usize>().ok());
            with_live(session, |m| Ok(m.hooks.dump_hud_tree(m.host.memory(), filter)))
        },
    );

    let _ = host.register_command(
        "pause_rows",
        "Dump live Pause grid rows and flow actions as JSON.",
        "[]",
        move |_args| with_live(session, |m| Ok(m.hooks.dump_pause_rows(m.host.memory()))),
    );

    let _ = host.register_command(
        "wheel_probe",
        "Read WeaponWheelRoot metadata, quick-select state and cached wheel inventory diagnostics.",
        "[]",
        move |_args| {
            with_live(session, |m| {
                let registry = m.hooks.dump_binding_registry(
                    m.host.memory(), Some(fwui_hooks::WEAPON_WHEEL_TYPE), false,
                );
                let scenes = m.hooks.dump_scene_summary(m.host.memory());
                let prompts = m.hooks.inspect_prompts(m.host.memory());
                let rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                let gs = &rt.game_state;
                let stashed_weapons: Vec<serde_json::Value> = gs
                    .weapons
                    .stashed_weapons
                    .iter()
                    .map(|w| {
                        serde_json::json!({
                            "name": w.name,
                            "hash": format!("{:#010x}", w.hash),
                            "cat": format!("{:?}", w.category),
                            "slot": format!("{:#010x}", w.slot_id),
                            "from_veh": w.from_veh_trunk,
                        })
                    })
                    .collect();
                let inventory_items_on_foot: Vec<serde_json::Value> = gs
                    .weapons
                    .inventory_items
                    .iter()
                    .filter(|i| i.available_on_foot)
                    .map(|i| {
                        serde_json::json!({
                            "name": i.name,
                            "cat": format!("{:?}", i.category),
                            "qty": i.quantity,
                            "eq": i.is_equipped,
                            "in_wardrobe": i.in_wardrobe,
                        })
                    })
                    .collect();
                let outfits: Vec<serde_json::Value> = gs
                    .weapons
                    .inventory_items
                    .iter()
                    .filter(|i| i.category == state::WheelCategory::Outfit)
                    .map(|i| {
                        serde_json::json!({
                            "name": i.name,
                            "hash": format!("{:#010x}", i.item_hash),
                            "eq": i.is_equipped,
                            "in_wardrobe": i.in_wardrobe,
                            "kids": i.child_items.len(),
                            "children": i.child_items.iter().take(8).map(|h| format!("{h:#010x}")).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                let probe = fwui_hooks::wheel_probe(&registry, &rt.quick_select);
                let report = serde_json::json!({
                    "quick_select": probe["quick_select"],
                    "weapon_wheel_root": probe["weapon_wheel_root"],
                    "ped_inv_id": gs.wheel_probe_ped_inv_id,
                    "raw_count": gs.wheel_probe_raw_count,
                    "active_char_hash": format!("{:#010x}", gs.weapons.active_char_hash),
                    "active_char_is_male": gs.weapons.active_char_is_male,
                    "char_roots_debug": gs.char_roots_debug(),
                    "last_trunk_debug": gs.weapons.last_trunk_debug,
                    "trunk_inv_id": gs.weapons.trunk_inv_id,
                    "trunk_available": gs.weapons.trunk_available,
                    "near_trunk": gs.weapons.near_trunk,
                    "trunk_door_open": gs.weapons.trunk_door_open,
                    "trunk_prompt_active": gs.weapons.trunk_prompt_active,
                    "trunk_count": gs.weapons.trunk_items.len(),
                    "stashed_weapons_count": stashed_weapons.len(),
                    "stashed_weapons": stashed_weapons,
                    "outfits_count": outfits.len(),
                    "outfits": outfits,
                    "inventory_items_count": gs.weapons.inventory_items.len(),
                    "inventory_items_on_foot": inventory_items_on_foot,
                    "prompts": {
                        "tab": prompts.tab_prompt_active,
                        "trunk": prompts.trunk_prompt_active,
                        "wheel": prompts.wheel_prompt_active,
                        "labels": prompts.active_cprompt_labels,
                    },
                    "items": gs.wheel_probe_items,
                    "scenes": scenes,
                });
                let text = report.to_string();
                if text.len() > 56_000 {
                    // Keep the binding and selection readable even with a large inventory.
                    let mut compact = probe;
                    compact["inventory_truncated"] = serde_json::json!(true);
                    return Ok(compact.to_string());
                }
                Ok(text)
            })
        },
    );

    let _ = host.register_command(
        "luau_status",
        "Return JSON status of the sandboxed Luau scripting runtime for the active pack.",
        "[]",
        move |_args| {
            with_live(session, |m| {
                let rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                serde_json::to_string(&rt.luau.status()).map_err(|e| e.to_string())
            })
        },
    );

    let _ = host.register_command(
        "prompts_dump",
        "Dump live bottom-right instructional prompts scene (0xE8EA_183F), PROMPT_TABLE, and parsed entries.",
        "[]",
        move |_args| {
            with_live(session, |m| {
                let dump = m.hooks.dump_prompts_bar(m.host.memory());
                serde_json::to_string(&dump).map_err(|e| e.to_string())
            })
        },
    );

    if !host.register_command(
        "trace",
        "Read-only UI and inventory tracing (off by default).",
        r#"[{"name":"action","type":"string"}]"#,
        move |args| with_live(session, |m| fwui_hooks::trace::command(&m.host, args)),
    ) {
        host.log(LogLevel::Warn, "viui: failed to register trace");
    }

    if !host.register_command(
        "keypad_input",
        "Direct keypad input (status, enable, disable, send <digits/bs>).",
        r#"[{"name":"action","type":"string","optional":true},{"name":"sequence","type":"string","optional":true}]"#,
        move |args| with_live(session, |m| {
            let mut rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
            let free = m.keypad_free(&rt);
            rt.keypad.command(args, free)
        }),
    ) {
        host.log(LogLevel::Warn, "viui: failed to register keypad_input");
    }

    if !host.register_command(
        "keypad_trace",
        "Read-only keypad tracing v2 (on, off, clear, status, dump, scripts, subs, inspect, bytecode <hash_hex> <offset> [len]).",
        r#"[{"name":"action","type":"string"},{"name":"hash_hex","type":"string","optional":true},{"name":"offset","type":"string","optional":true},{"name":"len","type":"string","optional":true}]"#,
        move |args| with_live(session, |m| keypad_trace::command(&m.host, args)),
    ) {
        host.log(LogLevel::Warn, "viui: failed to register keypad_trace");
    }

    let _ = host.register_command(
        "bindings_dump",
        "Read binding objects and registered types on the title thread.",
        r#"[{"name":"filter","type":"string","optional":true}]"#,
        move |args| {
            let (filter_type, include_all) = fwui_hooks::parse_bindings_dump_args(args)?;
            with_live(session, |m| {
                let dump = m.hooks.dump_binding_registry(m.host.memory(), filter_type, include_all);
                let mut text = serde_json::to_string(&dump).map_err(|e| e.to_string())?;
                if text.len() > 56_000 {
                    let mut slim = dump;
                    if let Some(obj) = slim.as_object_mut() {
                        obj.insert("truncated".into(), serde_json::Value::Bool(true));
                        obj.insert("size_capped".into(), serde_json::Value::Bool(true));
                        if filter_type.is_none()
                            && let Some(types) = obj.get_mut("types").and_then(|v| v.as_array_mut())
                        {
                            for t in types.iter_mut() {
                                if let Some(to) = t.as_object_mut() {
                                    to.remove("fields");
                                }
                            }
                        }
                    }
                    text = serde_json::to_string(&slim).map_err(|e| e.to_string())?;
                    while text.len() > 56_000 {
                        let shrunk = slim
                            .as_object_mut()
                            .and_then(|obj| obj.get_mut("types"))
                            .and_then(|v| v.as_array_mut())
                            .is_some_and(|types| {
                                if types.is_empty() {
                                    return false;
                                }
                                types.truncate(types.len() / 2);
                                true
                            });
                        if !shrunk {
                            break;
                        }
                        text = serde_json::to_string(&slim).map_err(|e| e.to_string())?;
                    }
                    while text.len() > 56_000 {
                        let shrunk = slim
                            .as_object_mut()
                            .and_then(|obj| obj.get_mut("objects"))
                            .and_then(|v| v.as_array_mut())
                            .is_some_and(|objs| {
                                if objs.is_empty() {
                                    return false;
                                }
                                objs.truncate(objs.len() / 2);
                                true
                            });
                        if !shrunk {
                            break;
                        }
                        text = serde_json::to_string(&slim).map_err(|e| e.to_string())?;
                    }
                }
                Ok(text)
            })
        },
    );

    let _ = host.register_command(
        "quick_select_dump",
        "Dump live HUD_QUICK_SELECT (0x2c790e9c) fwui widget tree (plus last open-wheel capture).",
        "[]",
        move |_args| {
            with_live(session, |m| {
                let live = m.hooks.dump_quick_select(m.host.memory());
                m.hooks.capture_open_quick_select(&live);
                let last_open = m.hooks.last_open_quick_select();
                let (snapshot, radio_snapshot) = m.rt.lock().ok().map(|rt| {
                    let radio = &rt.game_state.radio;
                    let radio_snapshot = serde_json::json!({
                        "in_vehicle": rt.game_state.vehicle.in_vehicle,
                        "active_station_index": radio.active_index,
                        "active_station_hash": format!("{:#010x}", radio.active_hash),
                        "station_count": radio.stations.len(),
                        "stations": radio.stations.iter().map(|s| serde_json::json!({
                            "index": s.index, "hash": format!("{:#010x}", s.hash), "name": s.name,
                        })).collect::<Vec<_>>(),
                    });
                    let qs = &rt.quick_select;
                    let slots: Vec<serde_json::Value> = qs
                        .slots
                        .iter()
                        .map(|sl| {
                            serde_json::json!({
                                "occupied": sl.occupied,
                                "item_name": sl.item_name,
                                "equipped": sl.equipped,
                                "can_accept": sl.can_accept,
                                "icon_node_ptr": format!("{:#x}", sl.icon_node_ptr),
                                "count_text": sl.count_text,
                                "cycle_index": sl.cycle_index,
                                "cycle_total": sl.cycle_total,
                            })
                        })
                        .collect();
                    let medicine: Vec<serde_json::Value> = qs
                        .medicine
                        .iter()
                        .map(|md| {
                            serde_json::json!({
                                "present": md.present,
                                "qty_text": md.qty_text,
                                "icon_node_ptr": format!("{:#x}", md.icon_node_ptr),
                            })
                        })
                        .collect();
                    let snapshot = serde_json::json!({
                        "open": qs.open,
                        "tab": format!("{:?}", qs.tab),
                        "selected_slot": qs.selected_slot,
                        "in_hand": qs.in_hand,
                        "center_title": qs.center_title,
                        "center_subtitle": qs.center_subtitle,
                        "slots": slots,
                        "medicine": medicine,
                    });
                    (snapshot, radio_snapshot)
                }).unwrap_or_default();
                let mut reply = serde_json::json!({
                    "live": live,
                    "last_open": last_open,
                    "radio_snapshot": radio_snapshot,
                    "snapshot": snapshot,
                });
                let mut text = serde_json::to_string(&reply).map_err(|e| e.to_string())?;
                if text.len() > 60_000 {
                    if let Some(obj) = reply.as_object_mut() {
                        obj.insert("reply_trimmed".into(), serde_json::Value::Bool(true));
                        obj.remove("last_open");
                        if let Some(imgs) = obj
                            .get_mut("live")
                            .and_then(|v| v.as_object_mut())
                            .and_then(|l| l.get_mut("station_images"))
                            .and_then(|v| v.as_array_mut())
                        {
                            for im in imgs.iter_mut() {
                                if let Some(io) = im.as_object_mut()
                                    && io.get("under_radio_carousel").and_then(|v| v.as_bool()) != Some(true)
                                    && io.get("visible").and_then(|v| v.as_bool()) != Some(true)
                                {
                                    io.remove("ancestry");
                                }
                            }
                        }
                    }
                    text = serde_json::to_string(&reply).map_err(|e| e.to_string())?;
                    if text.len() > 60_000 {
                        if let Some(vt) = reply
                            .as_object_mut()
                            .and_then(|o| o.get_mut("live"))
                            .and_then(|v| v.as_object_mut())
                            .and_then(|l| l.get_mut("visible_texts"))
                            .and_then(|v| v.as_array_mut())
                        {
                            vt.retain(|t| t.get("vis").and_then(|v| v.as_bool()) == Some(true));
                        }
                        text = serde_json::to_string(&reply).map_err(|e| e.to_string())?;
                    }
                    if text.len() > 60_000 {
                        if let Some(imgs) = reply
                            .as_object_mut()
                            .and_then(|o| o.get_mut("live"))
                            .and_then(|v| v.as_object_mut())
                            .and_then(|l| l.get_mut("station_images"))
                            .and_then(|v| v.as_array_mut())
                        {
                            for im in imgs.iter_mut() {
                                if let Some(io) = im.as_object_mut() {
                                    io.remove("ancestry");
                                }
                            }
                        }
                        text = serde_json::to_string(&reply).map_err(|e| e.to_string())?;
                    }
                }
                Ok(text)
            })
        },
    );

    let _ = host.register_command(
        "settings_dump",
        "Dump active SettingsVM tab, sections, and all rows (template, format hashes, values, live labels) as JSON.",
        "[]",
        move |_args| {
            with_live(session, |m| {
                let rt = m.rt.lock().map_err(|_| "lock poisoned".to_owned())?;
                let menu = if m.hooks.settings_is_pengvin() { &rt.custom_pengvin } else { &rt.custom_settings };
                let snap = &menu.snapshot;
                let tabs: Vec<serde_json::Value> = snap
                    .tabs
                    .iter()
                    .map(|t| serde_json::json!({ "index": t.index, "label": t.label, "tab_id": format!("{:#010x}", t.id),
                        "title_key": t.title_key, "secondary_key": t.secondary_key,
                        "layout_key": t.layout_key, "selected": t.selected }))
                    .collect();
                let sections: Vec<serde_json::Value> = snap
                    .sections
                    .iter()
                    .map(|sec| {
                        let items: Vec<serde_json::Value> = sec
                            .items
                            .iter()
                            .map(|it| {
                                serde_json::json!({
                                    "title": it.title,
                                    "tpl": format!("{:#010x}", it.template_hash),
                                    "fmt58": format!("{:#010x}", it.format_hash),
                                    "fmt5c": format!("{:#010x}", it.alt_format_hash),
                                    "conv_vt_rva": if it.converter_vt_rva != 0 {
                                        format!("{:#010x}", it.converter_vt_rva)
                                    } else {
                                        String::new()
                                    },
                                    "state": it.state,
                                    "disabled": it.disabled,
                                    "is_64bit": it.is_64bit,
                                    "is_u8": it.is_u8,
                                    "kind": format!("{:?}", it.kind),
                                    "display_value": it.display_value,
                                    "live_value": it.live_value,
                                    "options": it.options,
                                    "raw": it.raw_fields.iter().map(|v| format!("{v:#010x}")).collect::<Vec<_>>(),
                                })
                            })
                            .collect();
                        serde_json::json!({ "title": sec.title, "items": items })
                    })
                    .collect();
                Ok(serde_json::json!({
                    "vm_ptr": format!("{:#x}", snap.vm_ptr),
                    "active_tab": snap.active_tab,
                    "is_pengvin": snap.is_pengvin,
                    "interaction": menu.diagnostics(m.host.input().window_focused()),
                    "tabs": tabs,
                    "sections": sections,
                })
                .to_string())
            })
        },
    );
}

fn minimap_rect_px(live: fwui_hooks::MinimapLiveRect, sw: f32, sh: f32) -> Rect {
    let [x, y, w, h] = live.norm;
    Rect::new(x * sw, y * sh, w * sw, h * sh)
}

fn minimap_view(
    layout: &layout::HudLayout,
    live: Option<fwui_hooks::MinimapLiveRect>,
    editor_open: bool,
    sw: f32,
    sh: f32,
) -> Option<MinimapViewContext> {
    let elem = layout.find("minimap").filter(|e| e.visible)?;
    if let Some(live) = live {
        return Some(MinimapViewContext {
            rect: minimap_rect_px(live, sw, sh),
            active: true,
            expanded: live.expanded,
        });
    }
    editor_open.then(|| MinimapViewContext {
        rect: Rect::from_array(elem.screen_rect_px(sw, sh)),
        active: false,
        expanded: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state() -> ViuiStateSnapshot {
        ViuiStateSnapshot {
            enabled: false,
            theme: viui_sdk::ThemeSnapshot {
                pack_id: "sample".into(),
                pack_name: "Sample".into(),
                accent_hex: "#abcdef".into(),
                bg_hex: "#000000".into(),
                text_hex: "#ffffff".into(),
                corner_radius: 4.0,
            },
            hud: HudDisplayMode::Dynamic.snapshot(&Default::default()),
            layout: layout::HudLayout::default().state_snapshots(),
        }
    }

    #[test]
    fn focus_transitions_coalesce_independently_of_state_revision() {
        use InputMode::{HoldWheel, HudPassive, ModalCursor};
        let mut host = PluginHostState::default();
        for (mode, surface, captured, owner) in [
            (HudPassive, None, false, None),
            (ModalCursor, None, true, Some("panel")),
            (HoldWheel, Some("alert"), true, Some("alert")),
            (HudPassive, Some("alert"), false, Some("alert")),
            (HudPassive, None, false, None),
        ] {
            let focus = FocusState::from_mode(mode, surface);
            let mut events = Vec::new();
            for _ in 0..2 {
                host.collect_events(sample_state(), focus).publish(|topic, raw| {
                    assert_eq!(topic, TOPIC_FOCUS_CHANGED);
                    events.push(serde_json::from_str::<FocusChangedEvent>(raw).unwrap());
                });
            }
            assert_eq!(events, [FocusChangedEvent {
                schema: STATE_SCHEMA_VERSION,
                cursor_captured: captured,
                focus_owner: owner.map(str::to_owned),
            }]);
            assert_eq!(host.revision, 0);
        }
    }

    fn query(id: usize) -> StateQueryRequest {
        StateQueryRequest {
            schema: STATE_SCHEMA_VERSION,
            client_id: "test".into(),
            request_id: id.to_string(),
        }
    }

    #[test]
    fn query_limit_resets_on_drain_and_each_reply_refreshes_focus() {
        let mut host = PluginHostState::default();
        let focus = FocusState::from_mode(InputMode::ModalCursor, Some("editor"));
        host.last_focus = Some(focus);
        for id in 0..70 {
            assert_eq!(host.enqueue_query(query(id)), id < 64);
        }
        let batch = host.collect_events(sample_state(), focus);
        assert!(host.enqueue_query(query(70)));
        let (mut refreshes, mut replies) = (0, 0);
        assert!(!batch.publish(|topic, raw| match topic {
            TOPIC_FOCUS_CHANGED => {
                assert_eq!(raw, focus.payload());
                refreshes += 1;
            }
            TOPIC_STATE_REPLY => {
                let reply: StateReplyEvent = serde_json::from_str(raw).unwrap();
                assert_eq!(reply.request_id, replies.to_string());
                replies += 1;
            }
            _ => panic!("unexpected topic {topic}"),
        }));
        assert_eq!((refreshes, replies), (64, 64));
    }

    #[test]
    fn oversized_state_reply_reports_drop_without_losing_focus() {
        let mut host = PluginHostState::default();
        let mut state = sample_state();
        state.theme.pack_name = "x".repeat(MAX_EVENT_PAYLOAD_BYTES);
        assert!(host.enqueue_query(query(1)));
        let mut topics = Vec::new();
        assert!(host.collect_events(state, FocusState::default()).publish(|topic, _| {
            topics.push(topic.to_owned());
        }));
        assert_eq!(topics, [TOPIC_FOCUS_CHANGED]);
    }

    #[test]
    fn registrations_reject_invalid_fields_and_oversized_valid_json() {
        fn check<T: serde::de::DeserializeOwned>(
            valid: fn(&T) -> bool, mut value: serde_json::Value, field: &str,
        ) {
            let accepts = |raw: &str| registration(raw, valid).is_some();
            let mut raw = value.to_string();
            raw.push_str(&" ".repeat(MAX_EVENT_PAYLOAD_BYTES - raw.len()));
            assert!(accepts(&raw));
            raw.push(' ');
            assert!(!accepts(&raw));
            value[field] = " ".into();
            assert!(!accepts(&value.to_string()));
        }
        check(PluginRegistration::is_valid, serde_json::json!({
            "protocol": viui_sdk::VIUI_PROTOCOL_VERSION, "id": "test", "name": "Test", "version": "1"
        }), "id");
        check(PackDirRegistration::is_valid, serde_json::json!({
            "plugin_id": "test", "dir": "packs"
        }), "dir");
        check(PanelSpec::is_valid, serde_json::json!({
            "plugin_id": "test", "panel_id": "quick", "visible": true,
            "title": "Quick", "input_mode": "modal_cursor", "buttons": []
        }), "panel_id");
    }

    #[test]
    fn disabled_host_replies_once_per_query_and_coalesces_revisions() {
        let mut host = PluginHostState::default();
        let mut state = sample_state();
        for id in ["one", "two"] {
            host.queries.push(StateQueryRequest {
                schema: STATE_SCHEMA_VERSION,
                client_id: "test".into(),
                request_id: id.into(),
            });
        }
        let mut ids = Vec::new();
        host.collect_events(state.clone(), FocusState::default()).publish(|topic, raw| {
            if topic == TOPIC_FOCUS_CHANGED {
                assert_eq!(raw, FocusState::default().payload());
                return;
            }
            assert_eq!(topic, TOPIC_STATE_REPLY);
            let reply: StateReplyEvent = serde_json::from_str(raw).unwrap();
            assert_eq!(reply.schema, STATE_SCHEMA_VERSION);
            assert_eq!(reply.revision, 0);
            assert_eq!(reply.client_id, "test");
            assert_eq!(reply.state, state);
            ids.push(reply.request_id);
        });
        assert_eq!(ids, ["one", "two"]);
        host.collect_events(state.clone(), FocusState::default())
            .publish(|_, _| panic!("unchanged"));
        state.enabled = true;
        state.theme.corner_radius += 1.0;
        state.hud.show_health = true;
        state.layout[0].visible = !state.layout[0].visible;
        state.layout[1].scale += 0.1;
        let mut changes = Vec::new();
        for revision in 1..=2 {
            host.collect_events(state.clone(), FocusState::default()).publish(|topic, raw| {
                assert_eq!(topic, TOPIC_STATE_CHANGED);
                let event: StateChangedEvent = serde_json::from_str(raw).unwrap();
                assert_eq!(event.schema, STATE_SCHEMA_VERSION);
                assert_eq!(event.revision, revision);
                changes.push(event.changed);
            });
            host.collect_events(state.clone(), FocusState::default())
                .publish(|_, _| panic!("unchanged"));
            state.hud.show_armor = true;
        }
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0], ["enabled", "theme", "hud", "layout"]);
        assert_eq!(changes[1], ["hud"]);
    }

    #[test]
    fn panel_upserts_refresh_arbitration_on_visibility_and_mode_changes() {
        let mut host = PluginHostState::default();
        let mut panel = PanelSpec {
            plugin_id: "sample".into(),
            panel_id: "main".into(),
            title: "Test".into(),
            input_mode: InputMode::HoldWheel,
            visible: true,
            buttons: vec![],
        };
        assert!(host.upsert_panel(panel.clone()));
        panel.title = "Updated".into();
        assert!(!host.upsert_panel(panel.clone()));
        assert_eq!(host.panels[0].title, "Updated");
        panel.input_mode = InputMode::ModalCursor;
        assert!(host.upsert_panel(panel.clone()));
        assert_eq!(host.input_mode(InputMode::HudPassive), InputMode::ModalCursor);
        panel.visible = false;
        assert!(host.upsert_panel(panel));
        assert_eq!(host.input_mode(InputMode::HudPassive), InputMode::HudPassive);
    }

    #[test]
    fn unregister_is_scoped_idempotent_and_releases_modal_capture() {
        let mut host = PluginHostState::default();
        let panel = PanelSpec {
            plugin_id: "first".into(),
            panel_id: "main".into(),
            visible: true,
            title: "Test".into(),
            buttons: vec![],
            input_mode: InputMode::ModalCursor,
        };
        host.panels.push(panel.clone());
        host.panels.push(PanelSpec {
            plugin_id: "second".into(),
            ..panel
        });
        let mut request = UnregisterPanelRequest {
            plugin_id: "first".into(),
            panel_id: "main".into(),
        };
        assert!(host.unregister(&request));
        assert!(!host.unregister(&request));
        assert_eq!(
            host.input_mode(InputMode::HudPassive),
            InputMode::ModalCursor
        );
        request.plugin_id = "second".into();
        assert!(host.unregister(&request));
        assert_eq!(
            host.input_mode(InputMode::HudPassive),
            InputMode::HudPassive
        );
        assert_eq!(host.input_mode(InputMode::HoldWheel), InputMode::HoldWheel);
    }

    #[test]
    fn standalone_bus_subscribes_before_ready_without_external_listeners() {
        let bus = test_support::RecordingBus::default();
        let events = &bus;
        let handles = Mutex::new(Vec::new());
        assert!(init_plugin_bus(events, 0, &handles, FocusState::default));
        assert_eq!(handles.into_inner().unwrap(), [1, 2, 3, 4, 5].map(Subscription));
        let topics = bus.0.into_inner().unwrap();
        assert_eq!(
            topics,
            [
                TOPIC_REGISTER_PLUGIN,
                TOPIC_REGISTER_PACK_DIR,
                TOPIC_REGISTER_PANEL,
                TOPIC_STATE_QUERY,
                TOPIC_UNREGISTER_PANEL,
                TOPIC_READY,
                TOPIC_FOCUS_CHANGED
            ]
        );
    }

    #[test]
    fn keypad_probe_reports_hashes_and_roots_in_one_object() {
        let roots = serde_json::json!([{"idx": 1, "nodes": 3, "root_id": "0x0000000000000002"}]);
        let result = keypad_probe_json(vec!["0x00000003".into()], roots.clone(), vec![4]);
        assert_eq!(
            result,
            serde_json::json!({
                "active_action_count": 1, "active_actions": ["0x00000003"],
                "scene_roots": roots, "scaleform_movies": ["0x00000004"],
                "atm_candidate_hash": "0x81b00dfb",
            })
        );
    }

    #[test]
    fn prewarm_discovery_is_sorted_flat_and_bounded() {
        use std::{fs, os::unix::fs::symlink};
        let temp = crate::test_support::TempDir::uncreated("viui_prewarm");
        let root = temp.path().to_path_buf();
        let dir = root.join("assets");
        fs::create_dir_all(dir.join("nested.png")).unwrap();
        for file in ["c.ttf", "b.png", "a.OTF", "nested.png/x.png", "ignore.svg"] {
            fs::write(dir.join(file), []).unwrap();
        }
        symlink(dir.join("b.png"), dir.join("alias.png")).unwrap();
        let base = dir.canonicalize().unwrap();
        assert_eq!(
            PackPrewarmer::discover(&root),
            [
                WarmAsset::Font(base.join("a.OTF")),
                WarmAsset::Png(base.join("b.png")),
                WarmAsset::Font(base.join("c.ttf")),
            ]
        );
        for i in (0..70).rev() {
            fs::write(dir.join(format!("z{i:02}.png")), []).unwrap();
        }
        let queue = PackPrewarmer::discover(&root);
        assert_eq!(queue.len(), 64);
        assert_eq!(queue[63], WarmAsset::Png(base.join("z60.png")));
        fs::rename(&dir, root.join("other")).unwrap();
        symlink(root.join("other"), &dir).unwrap();
        assert!(PackPrewarmer::discover(&root).is_empty());
    }

    #[test]
    fn prewarm_budget_and_completion() {
        let mut warm = PackPrewarmer {
            key: Some(("test".into(), 1)),
            assets: (0..5)
                .map(|i| WarmAsset::Png(format!("{i}.png").into()))
                .collect(),
            ..Default::default()
        };
        for done in [2, 4, 5] {
            warm.advance(|_| true);
            assert_eq!(warm.done, done);
            assert_eq!(warm.complete(), done == 5);
        }
        warm.advance(|_| panic!("completed queue ran again"));
    }

    #[test]
    fn prewarm_fonts_get_exclusive_frames_and_failures_do_not_block() {
        let mut warm = PackPrewarmer {
            key: Some(("test".into(), 1)),
            assets: vec![
                WarmAsset::Png("a.png".into()),
                WarmAsset::Font("b.ttf".into()),
                WarmAsset::Png("c.png".into()),
            ],
            ..Default::default()
        };
        for done in 1..=3 {
            warm.advance(|asset| !matches!(asset, WarmAsset::Font(_)));
            assert_eq!(warm.done, done);
        }
        assert_eq!(warm.failed, 1);
        assert!(!warm.complete());
    }

    #[test]
    fn prewarm_resets_for_id_or_generation_only() {
        let surface = svg_atlas::tests::test_overlay();
        let atlas = svg_atlas::SvgAtlasCache::default();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../addons/viui-pack-ink-blade/packs/ink-blade");
        let mut warm = PackPrewarmer::default();
        for (id, generation) in [("a", 1), ("b", 1), ("b", 2)] {
            assert!(warm.sync(&surface, id, generation, &dir, &atlas));
            assert_eq!((warm.done, warm.failed), (0, 0));
            warm.advance(|_| false);
            assert!(!warm.sync(&surface, id, generation, &dir, &atlas));
            assert_eq!((warm.done, warm.failed), (1, 1));
        }
    }

    #[test]
    fn confirmed_pause_root_clears_stale_panel_gates_only_on_entry() {
        let mut radio = RadioPanel::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
        let mut vehicle = VehicleControlPanel::default();
        let mut weapons = WeaponPanel::default();
        radio.toggle();
        vehicle.toggle();
        weapons.toggle();
        prepare_pause_root(true, &mut radio, &mut vehicle, &mut weapons);
        assert!(!radio.open && !vehicle.open && !weapons.open);
        radio.toggle();
        prepare_pause_root(false, &mut radio, &mut vehicle, &mut weapons);
        assert!(radio.open);
    }

    #[test]
    fn menu_edges_ignore_repeats_and_clear_between_frames() {
        let mut pending = PendingKeys::default();
        pending.record(KeyOwner::Pause, VK_Q, true, 1);
        pending.record(KeyOwner::Pause, VK_E, false, 0);
        assert_eq!(pending.for_menu(KeyOwner::Pause), MenuKeys::default());
        for vk in [VK_Q, VK_E, VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_ESCAPE, VK_DELETE, VK_R, VK_F8] {
            pending.record(KeyOwner::Pause, vk, true, 0);
        }
        let frame = std::mem::take(&mut pending);
        assert_eq!(frame.for_menu(KeyOwner::Radio), MenuKeys::default());
        let edge = frame.for_menu(KeyOwner::Pause);
        assert!(edge.up && edge.down && edge.left && edge.right && edge.enter && edge.back);
        assert!(edge.tab_prev && edge.tab_next && edge.delete && edge.r && edge.f8);
        assert_eq!(pending.for_menu(KeyOwner::Pause), MenuKeys::default());
    }

    #[test]
    fn gamepad_back_edges_are_per_controller_and_reset_on_disconnect() {
        let held = AtomicUsize::new(0);
        assert!(pad_back_edge(&held, 0, true, PAD_B));
        assert!(!pad_back_edge(&held, 0, true, PAD_B));
        assert!(pad_back_edge(&held, 1, true, PAD_B));
        assert!(!pad_back_edge(&held, 1, false, PAD_B));
        assert!(pad_back_edge(&held, 1, true, PAD_B));
        assert!(!pad_back_edge(&held, 0, true, 0));
        assert!(pad_back_edge(&held, 0, true, PAD_B));
    }

    #[test]
    fn pengvin_custom_only_frame_reaches_renderer() {
        assert!(!overlay_idle(false, true, false, false));
    }

    #[test]
    fn pengvin_stock_pill_only_frame_reaches_renderer() {
        assert!(!overlay_idle(false, false, true, false));
    }

    #[test]
    fn keypad_hint_only_frame_reaches_renderer() {
        assert!(!overlay_idle(false, false, false, true));
        assert!(keypad_hint_visible(true, false, false, false, false, false, false, false));
        assert!(!keypad_hint_visible(false, false, false, false, false, false, false, false));
        for mask in 0..7 {
            assert!(!keypad_hint_visible(
                true,
                mask == 0,
                mask == 1,
                mask == 2,
                mask == 3,
                mask == 4,
                mask == 5,
                mask == 6,
            ));
        }
    }

    #[test]
    fn idle_frame_without_visible_surfaces_still_returns() {
        assert!(overlay_idle(false, false, false, false));
        assert!(!overlay_idle(true, false, false, false));
    }

    #[test]
    fn diagnostic_escape_arms_same_submenu_handoff_as_physical() {
        for target in [BackTarget::Settings, BackTarget::Pengvin, BackTarget::Help,
            BackTarget::Photo, BackTarget::SaveLoad] {
            let intent = BackIntent::for_page(Some(target), false);
            let (mut physical, mut diagnostic) = (0, 0);
            assert!(intent.accepted(|| physical += 1));
            assert!(intent.diagnostic_press(|| true, || diagnostic += 1));
            assert_eq!((physical, diagnostic), (1, 1));
            assert!(!intent.diagnostic_press(|| false, || diagnostic += 1));
            assert_eq!(diagnostic, 1);
        }
    }

    #[test]
    fn diagnostic_escape_does_not_double_dispatch() {
        let mut pending = None;
        let mut edges = Vec::new();
        let mut handoffs = 0;
        let intent = BackIntent::for_page(Some(BackTarget::Help), false);
        for expected in [true, false] {
            assert_eq!(intent.diagnostic_press(
                || press_key(&mut pending, VK_ESCAPE, |key, down| {
                    edges.push((key, down));
                    true
                }),
                || handoffs += 1,
            ), expected);
        }
        release_key(&mut pending, |key, down| {
            edges.push((key, down));
            true
        });
        assert_eq!(edges, [(VK_ESCAPE, true), (VK_ESCAPE, false)]);
        assert_eq!(handoffs, 1);
    }

    #[test]
    fn saveload_confirmation_does_not_arm_native_exit() {
        let intent = BackIntent::for_page(Some(BackTarget::SaveLoad), true);
        assert!(intent.accepted(|| panic!("unexpected handoff")));
        assert!(!intent.diagnostic_press(|| panic!("unexpected injection"), || panic!("handoff")));
    }

    #[test]
    fn nested_options_back_does_not_force_pause_root() {
        let intent = BackIntent::for_page(Some(BackTarget::Pengvin), false);
        let mut handoffs = 0;
        assert!(intent.diagnostic_press(|| true, || handoffs += 1));
        assert_eq!(handoffs, 1);
        let mut drawer = PauseDrawer::default();
        assert!(drawer.reconcile(PauseDrawerObservation::Covered, false, Instant::now()).yielding);
    }

    #[test]
    fn ui_back_requires_the_same_uncovered_custom_page() {
        use BackTarget::*;
        for target in [Settings, Pengvin, Help, SaveLoad, Photo] {
            let page = Some(target);
            assert_eq!(guard_back(page, None, true, false), Ok(target));
            assert_eq!(guard_back(page, page, true, false), Ok(target));
            assert_eq!(guard_back(page, page, true, true), Err("noop:covered"));
            assert_eq!(guard_back(page, None, false, false), Err("noop:stale"));
        }
        assert_eq!(guard_back(Some(Help), Some(Settings), true, false), Err("noop:page_changed"));
        assert_eq!(guard_back(None, None, true, false), Err("noop:no_custom_menu"));
    }

    #[test]
    fn disabled_ticks_skip_installation_until_enabled() {
        let mut calls = 0;
        install_hooks_if_enabled(false, || calls += 1);
        assert_eq!(calls, 0);
        install_hooks_if_enabled(true, || calls += 1);
        assert_eq!(calls, 1);
    }

    fn delete_test_page() -> SaveLoadSnapshot {
        SaveLoadSnapshot {
            active: true, ready: true, vm_attached: true, selected_index: 1, slot_count: 2,
            slots: [15, 7].into_iter().enumerate().map(|(i, physical_slot)| {
                fwui_hooks::SaveLoadSlotSnapshot {
                    index: i as u32 + 1, physical_slot, can_delete: true, ..Default::default()
                }
            }).collect(),
            ..Default::default()
        }
    }

    fn click_host_delete(menu: &mut CustomSaveLoadMenu, page: &SaveLoadSnapshot) -> Option<SaveLoadExecRequest> {
        let output = menu.render_confirm(
            &svg_atlas::tests::test_overlay(), &mut CustomFontCache::default(),
            input::PointerFrame { x: 750., y: 410., left_pressed: true, ..Default::default() },
            &theme::ThemePack::default().resolve(), page,
        );
        queued_saveload_action(output.action)
    }

    #[test]
    fn scripted_enter_respects_both_modal_owners() {
        let mut page = delete_test_page();
        let mut menu = CustomSaveLoadMenu::default();
        for action in ["load", "overwrite", "save"] {
            page.slots[0].action = action;
            page.slots[0].can_action = true;
            assert_eq!(saveload_key(&mut menu, &page, VK_RETURN, true), None);
            assert!(!menu.has_confirm());
            let request = saveload_key(&mut menu, &page, VK_RETURN, false);
            assert_eq!(request, (action == "save").then_some(SaveLoadExecRequest::ConfirmPrimary(15)));
            if action != "save" {
                assert!(menu.has_confirm());
                assert_eq!(saveload_key(&mut menu, &page, VK_RETURN, false), None);
                assert!(menu.has_confirm());
                menu.clear_confirm();
            }
        }
    }

    #[test]
    fn scripted_delete_key_requires_host_dialog_and_escape_cancels() {
        let page = delete_test_page();
        let mut menu = CustomSaveLoadMenu::default();
        for cancel in [true, false] {
            assert_eq!(saveload_key(&mut menu, &page, VK_DELETE, false), None);
            assert!(menu.has_confirm());
            assert_eq!(saveload_key(&mut menu, &page, VK_RETURN, false), None);
            assert_eq!(click_host_delete(&mut menu, &page), None);
            assert_eq!(saveload_key(&mut menu, &page, VK_DOWN, false), None);
            let key = if cancel { VK_ESCAPE } else { VK_RETURN };
            let result = saveload_key(&mut menu, &page, key, false);
            assert_eq!(result, (!cancel).then_some(SaveLoadExecRequest::DeleteConfirmed(15)));
            assert!(!menu.has_confirm());
        }
    }

    #[test]
    fn luau_delete_opens_host_modal_for_the_requested_physical_slot() {
        let page = delete_test_page();
        let mut luau = LuauRuntime::default();
        luau.load_pack("test", std::path::Path::new("."), 1, Some(
            "function on_render_saveload(ctx) viui.actions.saveload_delete(7) return true end"
        ));
        let (handled, actions) = luau.render_saveload(
            &svg_atlas::tests::test_overlay(), &mut CustomFontCache::default(),
            &mut svg_atlas::SvgAtlasCache::default(), FrameTiming::default(),
            input::PointerFrame::default(), &theme::ThemePack::default().resolve(), page.clone(),
        );
        assert!(handled);
        assert_eq!(actions, [LuauAction::SaveLoadDelete(7)]);
        let mut menu = CustomSaveLoadMenu::default();
        for action in actions {
            assert_eq!(request_saveload_action(&mut menu, &page, action), None);
        }
        assert!(menu.has_confirm());
        assert_eq!(click_host_delete(&mut menu, &page), None);
        for action in [LuauAction::SaveLoadDelete(15), LuauAction::SaveLoadConfirm(15)] {
            assert_eq!(request_saveload_action(&mut menu, &page, action), None);
        }
        assert_eq!(click_host_delete(&mut menu, &page), Some(SaveLoadExecRequest::DeleteConfirmed(7)));
        assert!(!menu.has_confirm());
        assert_eq!(click_host_delete(&mut menu, &page), None);
    }

    #[test]
    fn host_delete_rechecks_slot_eligibility_and_generation() {
        let mut page = delete_test_page();
        let mut menu = CustomSaveLoadMenu::default();
        assert!(!menu.open_delete_confirm_for_slot(&page, 8));
        page.ready = false;
        assert!(!menu.open_delete_confirm_for_slot(&page, 7));
        page.ready = true;
        assert!(menu.open_delete_confirm_for_slot(&page, 7));
        assert_eq!(click_host_delete(&mut menu, &page), None);
        page.generation += 1;
        assert_eq!(saveload_key(&mut menu, &page, VK_RETURN, false), None);
        assert!(menu.open_delete_confirm_for_slot(&page, 7));
        assert_eq!(click_host_delete(&mut menu, &page), None);
        page.slots[1].can_delete = false;
        assert_eq!(click_host_delete(&mut menu, &page), None);
        assert!(!menu.open_delete_confirm_for_slot(&page, 7));
        assert!(!menu.has_confirm());
    }

    #[test]
    fn saveload_back_does_not_require_an_attached_vm() {
        let page = SaveLoadSnapshot { active: true, vm_attached: false, ..Default::default() };
        let current = HookBridge::default().saveload_current(&page);
        assert!(!current);
        assert!(saveload_action_allowed(&LuauAction::SaveLoadBack, current));
        for action in [LuauAction::SaveLoadSelect(1), LuauAction::SaveLoadConfirm(1),
            LuauAction::SaveLoadDelete(1)] {
            assert!(!saveload_action_allowed(&action, current));
            assert!(saveload_action_allowed(&action, true));
        }
    }

    #[test]
    fn drawer_cancel_edges_do_not_repeat_or_replay_held_pad_under_a_child() {
        for key in [VK_ESCAPE, VK_BACK] {
            assert!(drawer_cancel_key(key, true, 0));
            assert!(!drawer_cancel_key(key, true, 1));
            assert!(!drawer_cancel_key(key, false, 0));
        }
        assert!(!drawer_cancel_key(VK_RETURN, true, 0));
        let mut drawer = PauseDrawer::default();
        assert!(drawer.pad_cancel_edge(PAD_B));
        drawer.reconcile(PauseDrawerObservation::Covered, true, Instant::now());
        assert!(!drawer.pad_cancel_edge(PAD_B));
        assert!(!drawer.pad_cancel_edge(0));
        assert!(drawer.pad_cancel_edge(PAD_B));
    }

    #[test]
    fn rejected_resume_yields_until_the_page_changes() {
        use PauseDrawerObservation::*;
        let now = Instant::now();
        for rc in [0, 2, u32::MAX, 1] {
            let mut drawer = PauseDrawer::default();
            assert_eq!(drawer.finish_resume(transitions::generation(), rc), rc == 1);
            for at in [now, now + DRAWER_TIMEOUT] {
                assert_eq!(drawer.reconcile(Root, false, at),
                    DrawerDecision { owned: false, yielding: rc != 1 });
            }
            drawer.reconcile(Detached, false, now);
            assert!(!drawer.reconcile(Root, false, now).yielding);
        }
    }

    #[test]
    fn drawer_entry_keeps_original_deadline_across_root_frames() {
        use PauseDrawerObservation::*;
        let now = Instant::now();
        let until = now + DRAWER_TIMEOUT;
        let midway = now + DRAWER_TIMEOUT / 2;
        for (next, at, owned) in [(Game, midway, true), (Root, until, false), (Detached, midway, false)] {
            let mut drawer = PauseDrawer { pending: DrawerPending::Entry(until), ..Default::default() };
            for observation in [Root, Covered, Root] {
                assert_eq!(drawer.reconcile(observation, false, now + DRAWER_TIMEOUT / 3),
                    DrawerDecision { owned: false, yielding: true });
                assert_eq!(drawer.pending, DrawerPending::Entry(until));
            }
            assert_eq!(drawer.reconcile(next, false, at), DrawerDecision { owned, yielding: false });
            assert_eq!(drawer.pending, DrawerPending::None);
        }
    }

    #[test]
    fn drawer_entry_and_unknown_timeout_yield_without_phantom_ownership() {
        use PauseDrawerObservation::*;
        let mut drawer = PauseDrawer::default();
        let now = Instant::now();
        let deadline = now + DRAWER_TIMEOUT;
        drawer.pending = DrawerPending::Entry(deadline);
        for at in [now, deadline, deadline + DRAWER_TIMEOUT] {
            assert_eq!(drawer.reconcile(Unknown, false, at), DrawerDecision { owned: false, yielding: true });
        }
        assert_eq!(drawer.pending, DrawerPending::TimedOut);
        assert_eq!(drawer.reconcile(Root, false, deadline), DrawerDecision { owned: false, yielding: false });
        assert_eq!(drawer.pending, DrawerPending::None);
        drawer.pending = DrawerPending::Entry(deadline);
        assert_eq!(drawer.reconcile(Game, false, now), DrawerDecision { owned: true, yielding: false });
        assert_eq!(drawer.pending, DrawerPending::None);
        assert!(drawer.reconcile(Unknown, true, now).yielding);
        assert!(!drawer.reconcile(Unknown, true, deadline).owned);
    }

    #[test]
    fn covered_preserves_only_actual_drawer_and_root_or_detach_clears_cancel() {
        use PauseDrawerObservation::*;
        let mut drawer = PauseDrawer::default();
        let now = Instant::now();
        for owned in [false, true] {
            assert_eq!(drawer.reconcile(Covered, owned, now), DrawerDecision { owned, yielding: true });
            let parent = if owned { Game } else { Root };
            assert_eq!(drawer.reconcile(parent, owned, now), DrawerDecision { owned, yielding: false });
        }
        for exit in [Root, Detached] {
            drawer.cancel(now);
            assert_eq!(drawer.reconcile(Game, true, now), DrawerDecision { owned: true, yielding: true });
            assert!(!drawer.reconcile(exit, true, now).owned);
            assert_eq!(drawer.pending, DrawerPending::None);
            // Mouse Back and remapped cancel need no key callback.
            assert!(!drawer.reconcile(exit, true, now).owned);
        }
    }

    #[test]
    fn pause_mode_switch_drops_requests_and_requires_enabled_replacement() {
        let mut dashboard = PauseDashboard::new(true, true);
        let mut drawer = PauseDrawer::default();
        for (enabled, replace) in [(false, true), (true, false), (true, true)] {
            drawer.cancel(Instant::now());
            dashboard.enabled = enabled;
            dashboard.replace_stock = replace;
            let mut luau = LuauRuntime::default();
            let mut input = InputRouter::default();
            luau.game_capture_zone = Some(Rect::new(0., 0., 100., 100.));
            input.set_passive_capture_zone(luau.game_capture_zone);
            assert!(input.on_mouse(0, 0, 0, 0, false));
            assert_eq!(drawer.switch_mode(&dashboard, &mut luau, &mut input), enabled && replace);
            assert!(luau.game_capture_zone.is_none());
            assert!(!input.on_mouse(0, 0, 0, 0, false));
            assert_eq!(drawer.pending, DrawerPending::None);
        }
    }

    #[derive(Default)]
    struct TextRecorder {
        busy: std::cell::Cell<bool>,
        focused: std::cell::Cell<bool>,
        collecting: std::cell::Cell<bool>,
        blocks: std::cell::Cell<usize>,
    }

    impl TextHost for TextRecorder {
        fn focus(&self, active: bool) -> bool {
            if active && self.busy.get() { return false; }
            self.focused.set(active);
            true
        }
        fn collect(&self, active: bool) { self.collecting.set(active); }
        fn block(&self) { self.blocks.set(self.blocks.get() + 1); }
    }

    fn text_access() -> SettingsAccess {
        SettingsAccess { enabled: true, custom: true, focused: true, attached: true, covered: false, alert: false }
    }

    #[test]
    fn text_focus_renews_until_blur_detach_disable_alert_subpage_or_stock() {
        let owner = TextOwner { generation: 1, pack: 2, pengvin: true };
        for lost in [
            SettingsAccess { focused: false, ..text_access() },
            SettingsAccess { attached: false, ..text_access() },
            SettingsAccess { enabled: false, ..text_access() },
            SettingsAccess { alert: true, ..text_access() },
            SettingsAccess { covered: true, ..text_access() },
            SettingsAccess { custom: false, ..text_access() },
        ] {
            let host = TextRecorder::default();
            let mut input = SettingsInput::default();
            host.busy.set(true);
            assert!(!input.acquire(&host, owner, text_access()));
            assert!(!host.collecting.get() && !host.focused.get() && input.owner.is_none());
            host.busy.set(false);
            for _ in 0..4 {
                assert!(input.acquire(&host, owner, text_access()));
                assert!(host.collecting.get() && host.focused.get());
            }
            assert!(!input.acquire(&host, owner, lost));
            assert_eq!(input.release(&host), Some(owner));
            assert!(!host.collecting.get() && !host.focused.get());
            assert_eq!(host.blocks.get(), 4);
            assert_eq!(input.release(&host), None);
        }
    }

    #[test]
    fn settings_text_consumes_vehicle_tab_navigation_and_complete_escape_gestures() {
        let mut input = SettingsInput::default();
        let host = TextRecorder::default();
        let owner = TextOwner { generation: 1, pack: 2, pengvin: false };
        assert!(input.acquire(&host, owner, text_access()));
        let mut pending = PendingKeys::default();
        for &key in b"QEZXCF" {
            let consumed = input.consume(key, true);
            if !consumed { pending.record(KeyOwner::Settings, key, true, 0); }
            assert!(consumed);
            assert!(input.consume(key, false));
        }
        assert!(pending.owner.is_none());
        assert!(!input.acquire(&host, TextOwner { generation: 2, ..owner }, text_access()));
        assert!(!input.acquire(&host, TextOwner { pack: 3, ..owner }, text_access()));
        assert!(input.consume(VK_ESCAPE, true));
        assert_eq!(input.release(&host), Some(owner));
        assert!(input.consume(VK_ESCAPE, true));
        assert!(input.consume(VK_ESCAPE, false));
        assert!(!input.consume(VK_ESCAPE, true));
        assert!(!input.consume(VK_ESCAPE, false));
    }

    #[test]
    fn settings_generation_change_discards_both_snapshots_and_queued_write() {
        let mut settings = CustomSettingsMenu::default();
        let mut pengvin = CustomPengvinMenu::default();
        let mut cache = custom_settings::SettingsOptionCache::default();
        settings.snapshot.vm_ptr = 0x12000;
        pengvin.snapshot.vm_ptr = 0x13000;
        cache.enrich(&mut settings.snapshot, 7, &Default::default(), |_, _| None);
        let mut row = custom_pengvin::test_action(0);
        row.kind = custom_settings::SettingValueKind::Bool(false);
        row.ptr = 0x14000;
        settings.snapshot.sections.push(custom_settings::SettingsSectionInfo { title: String::new(), items: vec![row] });
        let mut pending = MutationQueue::default();
        pending.push(&settings.snapshot, SettingsMutation::SetBool { ptr: 0x14000, value: true });
        assert!(validate_settings_generation(Some(7), &mut cache, &mut settings, &mut pengvin, &mut pending));
        assert!(!pending.empty());
        assert!(!validate_settings_generation(Some(8), &mut cache, &mut settings, &mut pengvin, &mut pending));
        assert_eq!((settings.snapshot.vm_ptr, pengvin.snapshot.vm_ptr), (0, 0));
        assert!(pending.empty() && cache.generation().is_none());
    }

    #[test]
    fn labels_are_scoped_to_menu_tab_item_generation_and_page_lifetime() {
        use custom_settings::{SettingValueKind, SettingsOptionCache, SettingsSectionInfo, SettingsSnapshot};
        let mut item = custom_pengvin::test_action(0);
        item.kind = SettingValueKind::Int { val: 0, min: 0, max: 1, step: 1 };
        let mut snap = SettingsSnapshot {
            sections: vec![SettingsSectionInfo { title: String::new(), items: vec![item] }],
            ..Default::default()
        };
        let live = std::collections::HashMap::from([("Action".to_owned(), "First".to_owned())]);
        let mut cache = SettingsOptionCache::default();
        let mut generation = 1;
        for change in 0..7 {
            cache.enrich(&mut snap, generation, &live, |_, _| None);
            cache.enrich(&mut snap, generation, &Default::default(), |_, _| None);
            assert_eq!(snap.sections[0].items[0].display_value, "First");
            match change {
                0 => snap.is_pengvin = true,
                1 => snap.active_tab += 1,
                2 => snap.sections[0].items[0].ptr += 1,
                3 => snap.vm_ptr += 1,
                4 => generation += 1,
                5 => cache.clear(),
                _ => {
                    let mut duplicate = snap.sections[0].items[0].clone();
                    duplicate.ptr += 1;
                    snap.sections[0].items.push(duplicate);
                    cache.enrich(&mut snap, generation, &live, |_, _| None);
                    assert!(snap.sections[0].items.iter().all(|i| i.live_value.is_empty()));
                }
            }
            cache.enrich(&mut snap, generation, &Default::default(), |_, _| None);
            assert!(snap.sections[0].items.iter().all(|i| i.display_value == "0"));
        }
    }

    #[test]
    fn only_enter_yields_pause_focus() {
        let row = PauseRowInfo {
            kind: PauseRowKind::Core, grid_id: 0, game_action: None, grid_ptr: 0,
            item_ptr: 0, id: 0, label: String::new(), event_hash: 0, flow_ctx: 0,
            flags_148: 0,
            enabled_153: true,
            vis_155: true,
            provider_available: None,
            accept_override_50: false,
            accept_stock_gate: None,
            accept_script_channel: None,
            accept_script_msg: None,
            has_accept_behavior: false,
            is_mission: false, is_danger: false,
        };
        let yields = |action| pause_yielding_focus(&Some(Request::new(1, action)));
        assert!(!pause_yielding_focus(&None));
        assert!(!yields(PauseAction::Resume));
        assert!(!yields(PauseAction::Navigate(PauseNavTarget::Game)));
        assert!(!yields(PauseAction::Row { row: row.clone(), from_game: false }));
        assert!(yields(PauseAction::Enter(row)));
    }

    #[test]
    fn diagnostic_hold_pairs_leave_taps_alone() {
        for (name, vk) in [
            ("esc", VK_ESCAPE), ("enter", VK_RETURN), ("backspace", VK_BACK), ("e", VK_E),
            ("up", VK_UP), ("down", VK_DOWN), ("left", VK_LEFT), ("right", VK_RIGHT),
            ("tab", VK_TAB), ("w", 0x57), ("a", 0x41), ("s", 0x53), ("d", 0x44), ("f", VK_F), ("x", 0x58),
        ] {
            assert_eq!(diagnostic_hold(&format!("{name}_down")), Some((vk, true)));
            assert_eq!(diagnostic_hold(&format!("{name}_up")), Some((vk, false)));
            assert_eq!(diagnostic_hold(name), None);
        }
        assert_eq!(diagnostic_hold("unknown_down"), None);
    }

    #[test]
    fn busy_queue_and_failed_release_balance_key_up() {
        let mut edges = Vec::new();
        let mut pending = None;
        for _ in 0..2 {
            assert!(press_key(&mut pending, VK_Q, |k, down| {
                edges.push((k, down));
                true
            }));
            assert!(!press_key(&mut pending, VK_E, |_, _| panic!("overwrote release")));
            release_key(&mut pending, |_, _| false);
            assert_eq!(pending, Some(VK_Q));
            release_key(&mut pending, |k, down| {
                edges.push((k, down));
                true
            });
            release_key(&mut pending, |_, _| panic!("duplicate release"));
            assert!(pending.is_none());
        }
        assert_eq!(edges, [(VK_Q, true), (VK_Q, false)].repeat(2));
        assert!(!press_key(&mut pending, VK_Q, |_, _| false));
        assert!(pending.is_none());
    }

    #[test]
    fn pending_wheel_activation_waits_then_fires_once() {
        let mut qs = QuickSelectSnapshot {
            open: true,
            tab: QuickSelectTab::Items,
            selected_slot: Some(1),
            ..Default::default()
        };
        qs.slots[2].occupied = true;
        qs.slots[2].node_ptr = 0x30000;
        let target = qs.target(2).unwrap();
        let mut pending = Some(PendingWheelActivate { target, frames_left: 12 });
        assert_eq!(tick_pending_wheel_activate(&mut pending, &qs), None);
        assert_eq!(pending.unwrap().frames_left, 11);
        qs.selected_slot = Some(2);
        qs.slots[2].can_accept = true;
        assert_eq!(tick_pending_wheel_activate(&mut pending, &qs), Some(target));
        assert_eq!(pending, None);
        assert_eq!(tick_pending_wheel_activate(&mut pending, &qs), None);
    }

    #[test]
    fn pending_wheel_activation_cancels_stale_expired_or_blocked_targets() {
        let mut qs = QuickSelectSnapshot {
            open: true,
            tab: QuickSelectTab::Items,
            selected_slot: Some(2),
            ..Default::default()
        };
        qs.slots[2].occupied = true;
        qs.slots[2].node_ptr = 0x30000;
        qs.slots[2].can_accept = true;
        let target = qs.target(2).unwrap();
        let cancelled = |wheel: &QuickSelectSnapshot, frames_left| {
            let mut pending = Some(PendingWheelActivate { target, frames_left });
            assert_eq!(tick_pending_wheel_activate(&mut pending, wheel), None);
            assert_eq!(pending, None);
        };
        cancelled(&qs, 0);
        qs.open = false;
        cancelled(&qs, 12);
        qs.open = true;
        qs.tab = QuickSelectTab::Weapons;
        cancelled(&qs, 12);
        qs.tab = QuickSelectTab::Items;
        qs.slots[2].node_ptr = 0x40000;
        cancelled(&qs, 12);
        qs.slots[2].node_ptr = 0x30000;
        qs.slots[2].can_accept = false;
        cancelled(&qs, 12);
    }

    #[test]
    fn wheel_requires_exact_slot_and_current_open_tab_and_scene() {
        let mut wheel = QuickSelectSnapshot {
            open: true,
            scene: 1,
            tab: QuickSelectTab::Items,
            selected_slot: Some(1),
            ..Default::default()
        };
        wheel.slots[2].occupied = true;
        wheel.slots[2].node_ptr = 0x30000;
        let req = Request::new(
            7,
            WheelActivation {
                target: wheel.target(2).unwrap(),
            },
        );
        assert!(!req.confirmed(7, &wheel));
        let before = wheel.clone();
        wheel.selected_slot = Some(2);
        assert!(!wheel_changed(&before, &wheel));
        assert!(req.confirmed(7, &wheel));
        assert!(!req.confirmed(8, &wheel));
        wheel.slots[2].cycle_index = 2;
        assert!(!req.confirmed(7, &wheel));
        wheel.slots[2].cycle_index = 0;
        wheel.tab = QuickSelectTab::Weapons;
        assert!(wheel_changed(&before, &wheel));
        wheel.tab = QuickSelectTab::Items;
        wheel.scene = 2;
        assert!(wheel_changed(&before, &wheel));
        wheel.open = false;
        assert!(!req.confirmed(7, &wheel));
    }

    #[test]
    fn pause_requests_cancel_on_generation_change_or_timeout() {
        for action in [
            PauseAction::Resume,
            PauseAction::Navigate(PauseNavTarget::Settings),
        ] {
            let mut req = Request::new(17, action);
            assert!(req.current(17));
            assert!(!req.current(18));
            req.deadline = Instant::now();
            assert!(!req.current(17));
        }
    }

    #[test]
    fn pause_rows_reject_recycled_nodes_and_changed_flows() {
        let row = PauseRowInfo {
            kind: PauseRowKind::Mission,
            grid_id: 1,
            game_action: None,
            grid_ptr: 0x10000,
            item_ptr: 0x20000,
            id: 2,
            label: "Retry".into(),
            event_hash: 3,
            flow_ctx: 0x30000,
            flags_148: 0,
            enabled_153: true,
            vis_155: true,
            provider_available: None,
            accept_override_50: false,
            accept_stock_gate: None,
            accept_script_channel: None,
            accept_script_msg: None,
            has_accept_behavior: false,
            is_mission: true,
            is_danger: false,
        };
        assert!(same_row(&row, &row));
        for other in [
            PauseRowInfo {
                id: 3,
                ..row.clone()
            },
            PauseRowInfo {
                grid_ptr: 0x40000,
                ..row.clone()
            },
            PauseRowInfo {
                event_hash: 0,
                ..row.clone()
            },
            PauseRowInfo {
                accept_script_msg: Some(0x6860_63b4),
                ..row.clone()
            },
            PauseRowInfo {
                flow_ctx: 0x50000,
                ..row.clone()
            },
        ] {
            assert!(!same_row(&row, &other));
        }
    }

    #[test]
    fn minimap_prefers_live_pixels_and_only_previews_missing_data_in_editor() {
        let mut layout = layout::HudLayout::default();
        let live = fwui_hooks::MinimapLiveRect {
            norm: [0.125, 0.5, 0.25, 0.25],
            expanded: true,
        };
        for editor in [false, true] {
            let view = minimap_view(&layout, Some(live), editor, 1920.0, 1080.0).unwrap();
            assert_eq!(view.rect, Rect::new(240.0, 540.0, 480.0, 270.0));
            assert!(view.active && view.expanded);
        }
        assert!(minimap_view(&layout, None, false, 1920.0, 1080.0).is_none());
        let preview = minimap_view(&layout, None, true, 1920.0, 1080.0).unwrap();
        assert!(!preview.active && !preview.expanded);
        let map = layout
            .elements
            .iter_mut()
            .find(|e| e.id == "minimap")
            .unwrap();
        assert_eq!(
            preview.rect,
            Rect::from_array(map.screen_rect_px(1920.0, 1080.0))
        );
        map.visible = false;
        assert!(minimap_view(&layout, Some(live), true, 1920.0, 1080.0).is_none());
    }

    #[test]
    fn quick_select_hide_guard_requires_matching_live_page_and_renderer() {
        use QuickSelectOwner::*;
        for (page, car, wheel, menu, expected) in [
            (None, false, true, true, Native),
            (Some(vehicle_menu::WEAPON_PAGE), true, true, true, Weapon),
            (Some(vehicle_menu::VEHICLE_WEAPON_PAGE), true, true, true, Weapon),
            (Some(vehicle_menu::VEHICLE_WEAPON_PAGE), true, false, true, Native),
            (Some(vehicle_menu::WEAPON_PAGE), false, false, true, Native),
            (Some(vehicle_menu::WEAPON_PAGE), false, true, false, Weapon),
            (Some(vehicle_menu::MAIN_PAGE), false, true, true, Native),
            (Some(vehicle_menu::MAIN_PAGE), true, true, false, Native),
            (Some(vehicle_menu::MAIN_PAGE), true, false, true, Vehicle),
            (Some(vehicle_menu::EPISODES_PAGE), true, false, true, Vehicle),
        ] {
            assert_eq!(QuickSelectOwner::classify(page, car, wheel, menu), expected);
        }
    }

    #[test]
    fn quick_select_closing_hold_suppresses_until_exit_finishes_or_native_page_opens() {
        let now = Instant::now();
        let soon = now + Duration::from_millis(200);
        let later = now + Duration::from_millis(1200);
        let past = now.checked_sub(Duration::from_millis(10)).unwrap_or(now);

        assert!(should_hold_qs_closing(None, QuickSelectOwner::Weapon, true, now, soon, later, false));
        assert!(should_hold_qs_closing(None, QuickSelectOwner::Weapon, true, now, past, later, true));
        assert!(!should_hold_qs_closing(None, QuickSelectOwner::Weapon, true, now, past, later, false));
        assert!(!should_hold_qs_closing(None, QuickSelectOwner::Weapon, true, now, past, past, true));
        assert!(!should_hold_qs_closing(None, QuickSelectOwner::Weapon, false, now, soon, later, true));
        assert!(!should_hold_qs_closing(None, QuickSelectOwner::Native, true, now, soon, later, true));
        assert!(!should_hold_qs_closing(
            Some(vehicle_menu::MAIN_PAGE),
            QuickSelectOwner::Weapon,
            true,
            now,
            soon,
            later,
            true,
        ));
    }

    #[test]
    fn vehicle_tune_requires_dispatch_and_retries_only_within_the_same_scene() {
        let menu = vehicle_menu::tests::snapshot(vehicle_menu::VehicleMenuTab::Radio);
        let mut radio = state::RadioSnapshot::default();
        radio.stations.push(state::RadioStationEntry { index: 0, hash: 42, name: "Test".into() });
        let cell = menu.cells.iter()
            .find(|c| c.intersects_viewport && Some(c.id) != menu.centered_cell).unwrap();
        let action = vehicle_menu::MenuAction::Select(cell.id, Some(42));
        assert_eq!(menu.selection_station(action, &radio), Some(42));
        let click = PendingVehicle::new(&menu, action).unwrap();
        let mut input = VehicleInput { pending: Some(click), ..Default::default() };
        for left in (0..CAROUSEL_STEP_BUSY_TICKS).rev() {
            assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| VehicleDispatch::Busy), None);
            assert_eq!(input.pending, Some(PendingVehicle { busy_ticks_left: left, direction: -1, steps_remaining: 2, ..click }));
        }
        assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| VehicleDispatch::Busy), None);
        assert!(input.pending.is_none());

        input.pending = Some(click);
        assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| VehicleDispatch::Busy), None);
        assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| VehicleDispatch::Submitted),
            Some(RadioCommand::TuneStation { index: None, hash: 42 }));
        assert!(input.pending.is_none());
        input.pending = Some(PendingVehicle { generation: menu.generation + 1, ..click });
        assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| panic!("stale click")), None);
        assert!(input.pending.is_none());
    }

    #[test]
    fn vehicle_retry_rejects_recycled_cell_in_same_generation() {
        let mut menu = vehicle_menu::tests::snapshot(vehicle_menu::VehicleMenuTab::Radio);
        let mut radio = state::RadioSnapshot::default();
        radio.stations.push(state::RadioStationEntry { index: 0, hash: 42, name: "Test".into() });
        let id = menu.cells.iter().find(|c| c.intersects_viewport && Some(c.id) != menu.centered_cell).unwrap().id;
        let action = vehicle_menu::MenuAction::Select(id, Some(42));
        let mut input = VehicleInput::default();
        input.capture(&menu, action, "click");
        assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| VehicleDispatch::Busy), None);
        assert_eq!(input.pending.unwrap().generation, menu.generation);
        menu.cells[id - 1].texture_key ^= 1;
        assert_eq!(menu.selection_station(action, &radio), Some(42));
        assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| panic!("recycled item")), None);
        assert!(input.pending.is_none());
    }

    #[test]
    fn vehicle_retry_rejects_changed_center_binding_without_explicit_station() {
        let mut menu = vehicle_menu::tests::snapshot(vehicle_menu::VehicleMenuTab::Radio);
        let radio = state::RadioSnapshot::default();
        let action = vehicle_menu::MenuAction::Select(menu.centered_cell.unwrap(), None);
        menu.carousel_hash = Some(42);
        let mut input = VehicleInput::default();
        input.capture(&menu, action, "click");
        assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| VehicleDispatch::Busy), None);
        assert!(input.pending.is_some());
        menu.carousel_hash = Some(43);
        assert_eq!(input.dispatch_vehicle_action(&menu, &radio, |_, _| panic!("changed station")), None);
        assert!(input.pending.is_none());
    }

    #[test]
    fn vehicle_tune_is_only_for_valid_explicit_station_after_success() {
        use vehicle_menu::MenuAction::Select;
        let mut menu = vehicle_menu::tests::snapshot(vehicle_menu::VehicleMenuTab::Radio);
        let mut radio = state::RadioSnapshot::default();
        radio.stations.push(state::RadioStationEntry { index: 0, hash: 42, name: "Test".into() });
        let mut input = VehicleInput::default();
        let id = menu.centered_cell.unwrap();
        for outcome in [VehicleDispatch::Submitted, VehicleDispatch::ReachedTarget, VehicleDispatch::Rejected] {
            for binding in [None, Some(42)] {
                menu.carousel_hash = binding;
                for known in [None, Some(42), Some(99)] {
                    input.capture(&menu, Select(id, known), if known.is_some() { "luau" } else { "click" });
                    let cmd = input.dispatch_vehicle_action(&menu, &radio, |_, _| outcome);
                    assert_eq!(cmd, (known == Some(42) && outcome != VehicleDispatch::Rejected)
                        .then_some(RadioCommand::TuneStation { index: None, hash: 42 }));
                    assert!(input.pending.is_none());
                }
            }
        }
    }

    #[test]
    fn vehicle_trace_retains_last_sixteen_events_and_is_quiet_when_idle() {
        let menu = vehicle_menu::tests::snapshot(vehicle_menu::VehicleMenuTab::Radio);
        let radio = state::RadioSnapshot::default();
        let mut input = VehicleInput::default();
        for _ in 0..10 {
            input.capture(&menu, vehicle_menu::MenuAction::Select(5, None), "wheel");
            input.dispatch_vehicle_action(&menu, &radio, |_, _| VehicleDispatch::Submitted);
        }
        input.dispatch_vehicle_action(&menu, &radio, |_, _| panic!("idle dispatch"));
        assert_eq!(input.trace.len(), 16);
        assert_eq!(input.trace[0]["seq"], 5);
        assert_eq!(input.trace[0]["reason"], "wheel");
        assert_eq!(input.trace[15]["seq"], 20);
        for key in ["action", "outcome", "reason", "tab", "generation", "list", "view", "fc", "fc_is_primary",
            "focused_before", "focused_after", "pub_before", "target_pub", "pub_after", "view_latch",
            "view_shift", "view_anim_old", "view_anim_new", "navigate_eax", "enqueued_event"] {
            assert!(input.trace[15].get(key).is_some(), "missing {key}");
        }
    }

    #[test]
    fn game_target_requires_game_or_an_active_entry() {
        let now = Instant::now();
        let navigate = PauseAction::Navigate(PauseNavTarget::Game);
        let enter = PauseAction::Enter(fwui_hooks::test_pause_core(1));
        for (game, action, drawer, retained) in [
            (false, None, DrawerPending::None, false),
            (false, None, DrawerPending::TimedOut, false),
            (false, Some(&navigate), DrawerPending::None, true),
            (false, Some(&enter), DrawerPending::None, true),
            (false, None, DrawerPending::Entry(now + DRAWER_TIMEOUT), true),
            (true, None, DrawerPending::None, true),
        ] {
            let mut pending = Some(Request::new(1, PauseNavTarget::SaveGame));
            let compatible = game_target_compatible(game, action, &drawer);
            assert!(advance_game_target(&mut pending, compatible, game, &[], now).is_none());
            assert_eq!(pending.is_some(), retained);
        }
    }

    #[test]
    fn game_target_survives_yield_and_waits_for_an_actionable_row() {
        let mut pending = Some(Request::new(1, PauseNavTarget::SaveGame));
        let now = Instant::now();
        let deadline = pending.as_ref().unwrap().deadline;
        let mut save = fwui_hooks::test_pause_core(1);
        save.kind = PauseRowKind::GameSubdrawer;
        save.game_action = Some("save");
        save.event_hash = 1;
        save.flow_ctx = 0x10000;
        let rows = std::slice::from_ref(&save);
        let mut drawer = PauseDrawer { pending: DrawerPending::Entry(now + DRAWER_TIMEOUT), ..Default::default() };
        use PauseDrawerObservation::*;
        for observation in [Root, Covered, Unknown] {
            let decision = drawer.reconcile(observation, false, now);
            assert!(decision.yielding && !decision.owned);
            assert!(advance_game_target(&mut pending, true, decision.owned, rows, now).is_none());
            assert_eq!(pending.as_ref().unwrap().deadline, deadline);
        }
        let game = drawer.reconcile(Game, false, now);
        assert!(game.owned && !game.yielding);
        assert!(advance_game_target(&mut pending, true, true, &[], now).is_none());
        save.enabled_153 = false;
        assert!(advance_game_target(&mut pending, true, true, &[save.clone()], now).is_none());
        assert_eq!(pending.as_ref().unwrap().deadline, deadline);
        save.enabled_153 = true;
        assert_eq!(advance_game_target(&mut pending, true, true, &[save], now).unwrap().id, 1);
        assert!(pending.is_none());
    }

    #[test]
    fn game_target_clears_on_dismissal_or_expiry_even_while_yielding() {
        let now = Instant::now();
        for (compatible, ready) in [(false, false), (true, false), (true, true)] {
            let request = Request::new(1, PauseNavTarget::LoadGame);
            let tick = if compatible { request.deadline } else { now };
            let mut pending = Some(request);
            assert!(advance_game_target(&mut pending, compatible, ready, &[], tick).is_none());
            assert!(pending.is_none());
        }
    }

    #[test]
    fn game_subdrawer_target_chaining_resolves_only_matching_live_row() {
        assert!(is_game_subdrawer_target(PauseNavTarget::SaveGame));
        assert!(is_game_subdrawer_target(PauseNavTarget::LoadGame));
        assert!(is_game_subdrawer_target(PauseNavTarget::NewGame));
        assert!(!is_game_subdrawer_target(PauseNavTarget::Settings));
        assert!(!is_game_subdrawer_target(PauseNavTarget::Game));

        let mut save = fwui_hooks::test_pause_core(0xEB64_30A1_770F_1A11);
        save.kind = PauseRowKind::GameSubdrawer;
        save.game_action = Some("save");
        let mut load = fwui_hooks::test_pause_core(0x42CB_BD79_770F_1A11);
        load.kind = PauseRowKind::GameSubdrawer;
        load.game_action = Some("load");
        assert!(resolve_pending_game_row(&[load.clone()], PauseNavTarget::SaveGame).is_none());
        assert_eq!(
            resolve_pending_game_row(&[load, save.clone()], PauseNavTarget::SaveGame)
                .as_ref()
                .map(|r| r.id),
            Some(save.id)
        );
    }
}

fn game_subdrawer_action(target: PauseNavTarget) -> Option<&'static str> {
    match target {
        PauseNavTarget::SaveGame => Some("save"),
        PauseNavTarget::LoadGame => Some("load"),
        PauseNavTarget::NewGame => Some("new"),
        _ => None,
    }
}

fn is_game_subdrawer_target(target: PauseNavTarget) -> bool {
    game_subdrawer_action(target).is_some()
}

fn advance_game_target(
    pending: &mut Option<Request<PauseNavTarget>>,
    compatible: bool,
    game_ready: bool,
    rows: &[PauseRowInfo],
    now: Instant,
) -> Option<PauseRowInfo> {
    let target = pending.as_ref()?;
    if !compatible || now >= target.deadline {
        *pending = None;
        return None;
    }
    if !game_ready {
        return None;
    }
    let row = resolve_pending_game_row(rows, target.action).filter(PauseRowInfo::actionable)?;
    *pending = None;
    Some(row)
}

fn resolve_pending_game_row(
    live_rows: &[PauseRowInfo],
    target: PauseNavTarget,
) -> Option<PauseRowInfo> {
    let action = game_subdrawer_action(target)?;
    live_rows
        .iter()
        .find(|r| r.kind == PauseRowKind::GameSubdrawer && r.game_action == Some(action))
        .cloned()
}

fn should_hold_qs_closing(
    raw_qs_page: Option<u32>,
    closing_owner: QuickSelectOwner,
    replacement_enabled: bool,
    now: Instant,
    min_until: Instant,
    max_until: Instant,
    children_recently_visible: bool,
) -> bool {
    raw_qs_page.is_none()
        && closing_owner != QuickSelectOwner::Native
        && replacement_enabled
        && (now < min_until || (now < max_until && children_recently_visible))
}
