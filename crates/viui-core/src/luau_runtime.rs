//! Sandboxed Luau scripting runtime (`mlua` Luau VM) for hot-reloadable pack UI scripts.
//!
//! Each pack may provide a `ui.luau` script exporting optional callbacks:
//! - `on_render_wheel(ctx) -> bool`
//! - `on_render_hud(ctx) -> bool`
//! - `on_render_radio(ctx) -> bool`
//! - `on_render_vehicle_menu(ctx) -> bool`
//! - `on_render_minimap(ctx) -> bool`
//! - `on_render_prompts(ctx) -> bool`
//! - `on_render_pause(ctx) -> bool`
//! - `on_render_game(ctx) -> bool`, optionally followed by a mouse capture rect `{x,y,w,h}`
//! - `on_render_help(ctx) -> bool`
//! - `on_render_saveload(ctx) -> bool`
//! - `on_saveload_has_confirm() -> bool` (blocks host activation while a scripted dialog is open)
//! - `on_saveload_dismiss_confirm() -> bool` (true consumes Back inside a scripted dialog)
//! - `on_render_alert(ctx) -> bool`
//! - `on_render_photo(ctx) -> bool`
//! - `on_render_settings(ctx) -> bool`
//! - `on_render_pengvin(ctx) -> bool`
//!
//! All callbacks run inside Luau's strict sandbox with a 16 MiB memory cap and a per-frame
//! instruction interrupt budget. If a script errors or returns `false`, VIUI falls back cleanly
//! to the built-in Rust renderer without affecting gameplay.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value};
use crate::host::draw::{MeshVertex, Overlay};

use crate::custom_settings::{SettingValueKind, SettingsMutation, SettingsSnapshot};
use crate::fwui_hooks::{
    AlertModalSnapshot, HelpSnapshot, PauseActivitySnapshot, PauseRowInfo, PhotoTelemetrySnapshot, PromptsBarSnapshot,
    QuickSelectSnapshot, QuickSelectTab, SaveLoadSnapshot, NativeArtwork, NativeArtworkAnchor,
};
use crate::vehicle_menu::{MenuAction, VehicleMenuSnapshot, station_position, valid_rect};
#[cfg(test)]
use crate::vehicle_menu::VehicleMenuTab;
use crate::input::PointerFrame;
use crate::layout::HudLayout;
use crate::radio_panel::RadioPanel;
use crate::render::{CustomFontCache, Rect};
use crate::radio_library::{LibraryCommand, RepeatMode, Track};
use crate::state::{HudTelemetrySnapshot, RadioCommand, RadioSnapshot, VehicleCommand, VehicleSnapshot};
use crate::svg_atlas::{SvgAtlasCache, station_slug};
use crate::theme::{ColorRgba, ResolvedTheme};

const MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
/// Interrupt ticks allowed per callback before aborting (Luau fires every ~few VM ops).
const FRAME_INTERRUPT_BUDGET: u32 = 25_000;

/// Safe, validated action requested by a Luau UI script and executed by `ViuiMod`.
#[derive(Clone, Debug, PartialEq)]
pub enum LuauAction {
    ToggleTab,
    ActivateItem,
    SelectWheelSlot(usize),
    ActivateWheelSlot(usize),
    VehicleMenu(MenuAction),
    UseHealth,
    TuneRadio(usize),
    RadioCommand(RadioCommand),
    RadioToggle,
    RadioToggleFavorite(u32),
    RadioClose,
    VehicleCmd(VehicleCommand),
    PauseResume,
    PauseNav(String),
    PauseRowIndex(usize),
    HelpSelect(u32, u32),
    HelpBack,
    SaveLoadBack,
    SaveLoadSelect(u32),
    SaveLoadConfirm(u32),
    SaveLoadDelete(u32),
    PhotoSelectTab(u32),
    PhotoSelectRow(u32),
    PhotoStep { row: u32, delta: i32 },
    PhotoSetFrac { row: u32, frac: f32 },
    PhotoActivateRow(u32),
    PhotoAction(String),
    AlertRespond(bool),
    OpenEditor,
    ToggleVehicle,
    ToggleRadio,
    ToggleWeapons,
    ToggleReplaceEsc,
    ToggleCustomSettings,
    ToggleReplaceWheel,
    CycleModularHud,
    SelectPack(String),
    NextPack,
    SettingsSelectTab(usize),
    SettingsBack,
    SettingsToggleStock,
    SettingsRestoreFocused(Option<usize>),
    SettingsMutation(SettingsMutation),
}

/// Optional wheel behavior overrides requested by the active Luau script (`viui.config.set_wheel_fx`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelFxConfig {
    pub time_scale: Option<f32>,
    pub blur: Option<bool>,
    pub free_cursor: bool,
}

/// Per-frame timing passed to all Luau render hooks as `ctx.time`.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameTiming {
    pub dt: f32,
    pub elapsed: f32,
    pub frame: u64,
}

/// Pause menu state shared by the root and Game hooks.
pub struct PauseViewContext<'a> {
    pub page: &'static str,
    pub replace_stock: bool,
    pub custom_settings: bool,
    pub replace_wheel: bool,
    pub hud_mode: &'a str,
    pub hud_active: bool,
    pub active_pack_id: &'a str,
    pub active_pack_name: &'a str,
    pub packs: &'a [(String, String, bool)], // (id, name, has_script)
    pub live_rows: &'a [PauseRowInfo],
    pub activity: Option<&'a PauseActivitySnapshot>,
    pub game_available: [bool; 3],
}

/// Snapshot summary exposed via `mod.viui.luau_status`.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct LuauStatus {
    pub pack_id: String,
    pub loaded: bool,
    pub has_wheel_hook: bool,
    pub has_hud_hook: bool,
    pub has_radio_hook: bool,
    pub has_minimap_hook: bool,
    pub has_prompts_hook: bool,
    pub has_pause_hook: bool,
    pub has_game_hook: bool,
    pub has_help_hook: bool,
    pub has_saveload_hook: bool,
    pub has_alert_hook: bool,
    pub has_photo_hook: bool,
    pub has_settings_hook: bool,
    pub has_pengvin_hook: bool,
    pub has_transition_hook: bool,
    pub pending_canvases: usize,
    pub frames_rendered: u64,
    pub last_error: Option<String>,
}

struct CachedCanvasImage {
    canvas_id: u32,
    w: u32,
    h: u32,
}

type SettingHandle = (usize, bool, bool, u32, bool);

struct CarouselHandles {
    // Measured screen destinations are immutable. No script can reposition the mask.
    cells: Vec<(usize, Rect, NativeArtworkAnchor)>,
    station: Option<(usize, u32)>,
}

struct ScopedDrawState {
    overlay_ptr: AtomicUsize,
    fonts_ptr: AtomicUsize,
    atlas_ptr: AtomicUsize,
    clip_depth: AtomicU32,
    pack_dir: Mutex<PathBuf>,
    actions: Mutex<Vec<LuauAction>>,
    photo_capture_zone: Mutex<Option<[f32; 4]>>,
    wheel_fx: Mutex<WheelFxConfig>,
    canvas_images: Mutex<HashMap<String, CachedCanvasImage>>,
    pending_destroy_canvases: Mutex<Vec<u32>>,
    /// Safe 1-based handle table mapping Luau `item.id` -> `(live ptr, is_64bit, is_u8, action_hash, is_pengvin)`.
    settings_item_ptrs: Mutex<Vec<SettingHandle>>,
    /// Safe handle table for native `HUD_QUICK_SELECT` `fwuiImage` icon nodes during `on_render_wheel`.
    wheel_slot_icon_ptrs: Mutex<[usize; 8]>,
    wheel_med_icon_ptrs: Mutex<[usize; 2]>,
    artwork_anchors: Mutex<Vec<NativeArtworkAnchor>>,
    carousel: Mutex<Option<CarouselHandles>>,
    screen_size: Mutex<(f32, f32)>,
}

impl ScopedDrawState {
    fn new() -> Self {
        Self {
            overlay_ptr: AtomicUsize::new(0),
            fonts_ptr: AtomicUsize::new(0),
            atlas_ptr: AtomicUsize::new(0),
            clip_depth: AtomicU32::new(0),
            pack_dir: Mutex::new(PathBuf::new()),
            actions: Mutex::new(Vec::new()),
            photo_capture_zone: Mutex::new(None),
            wheel_fx: Mutex::new(WheelFxConfig::default()),
            canvas_images: Mutex::new(HashMap::new()),
            pending_destroy_canvases: Mutex::new(Vec::new()),
            settings_item_ptrs: Mutex::new(Vec::new()),
            wheel_slot_icon_ptrs: Mutex::new([0; 8]),
            wheel_med_icon_ptrs: Mutex::new([0; 2]),
            artwork_anchors: Mutex::new(Vec::new()),
            carousel: Mutex::new(None),
            screen_size: Mutex::new((1280.0, 720.0)),
        }
    }

    fn drain_canvases(&self, surface: &Overlay) {
        if let Ok(mut pending) = self.pending_destroy_canvases.lock() {
            for id in pending.drain(..) {
                surface.canvas_destroy(id);
            }
        }
    }

    fn release_canvas_images(&self, surface: Option<&Overlay>) {
        if let Ok(mut map) = self.canvas_images.lock() {
            if let Some(ov) = surface {
                for (_, img) in map.drain() {
                    ov.canvas_destroy(img.canvas_id);
                }
                self.drain_canvases(ov);
            } else if let Ok(mut pending) = self.pending_destroy_canvases.lock() {
                for (_, img) in map.drain() {
                    pending.push(img.canvas_id);
                }
            } else {
                map.clear();
            }
        }
    }

    fn with_fonts<R>(&self, f: impl FnOnce(&mut CustomFontCache) -> R) -> Option<R> {
        let addr = self.fonts_ptr.load(Ordering::Acquire);
        if addr == 0 {
            return None;
        }
        // SAFETY: `OverlayGuard` guarantees `fonts_ptr` is only non-zero during synchronous overlay().
        Some(f(unsafe { &mut *(addr as *mut CustomFontCache) }))
    }

    fn with_atlas(&self, f: impl FnOnce(&mut SvgAtlasCache) -> bool) -> bool {
        let addr = self.atlas_ptr.load(Ordering::Acquire);
        // SAFETY: OverlayGuard holds the exclusive frame borrow until this synchronous
        // hook returns. Atlas operations never call back into Luau.
        addr != 0 && f(unsafe { &mut *(addr as *mut SvgAtlasCache) })
    }

    fn draw_asset(&self, f: impl FnOnce(&Overlay, &mut SvgAtlasCache) -> bool) -> bool {
        self.with_overlay(|ov| self.with_atlas(|atlas| f(ov, atlas)))
            .unwrap_or(false)
    }

    fn get_or_load_canvas_image(&self, ov: &Overlay, rel_path: &str) -> Option<(u32, u32, u32)> {
        let abs = self.resolve_pack_image(rel_path)?;
        if let Ok(map) = self.canvas_images.lock()
            && let Some(c) = map.get(&abs)
        {
            return Some((c.canvas_id, c.w, c.h));
        }
        let file = File::open(&abs).ok()?;
        let mut decoder = png::Decoder::new(BufReader::new(file));
        decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::EXPAND);
        let mut reader = decoder.read_info().ok()?;
        let buf_len = reader.output_buffer_size()?;
        let mut buf = vec![0u8; buf_len];
        let info = reader.next_frame(&mut buf).ok()?;
        let w = info.width;
        let h = info.height;
        if w == 0 || h == 0 || w > 4096 || h > 4096 {
            return None;
        }
        let src = &buf[..info.buffer_size()];
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => src.to_vec(),
            png::ColorType::Rgb => {
                let mut out = Vec::with_capacity((w * h * 4) as usize);
                for px in src.chunks_exact(3) {
                    out.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
                out
            }
            png::ColorType::GrayscaleAlpha => {
                let mut out = Vec::with_capacity((w * h * 4) as usize);
                for px in src.chunks_exact(2) {
                    out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
                out
            }
            png::ColorType::Grayscale => {
                let mut out = Vec::with_capacity((w * h * 4) as usize);
                for &g in src {
                    out.extend_from_slice(&[g, g, g, 255]);
                }
                out
            }
            _ => return None,
        };
        let canvas_id = ov.canvas_create(w, h)?;
        if !ov.canvas_update(canvas_id, &rgba, w * 4) {
            ov.canvas_destroy(canvas_id);
            return None;
        }
        if let Ok(mut map) = self.canvas_images.lock() {
            if map.len() >= 32
                && let Some(evict_key) = map.keys().next().cloned()
                && let Some(evicted) = map.remove(&evict_key)
            {
                ov.canvas_destroy(evicted.canvas_id);
            }
            map.insert(abs, CachedCanvasImage { canvas_id, w, h });
        }
        Some((canvas_id, w, h))
    }

    fn setting_handle(&self, id: usize) -> Option<SettingHandle> {
        let table = self.settings_item_ptrs.lock().ok()?;
        let handle = *table.get(id.checked_sub(1)?)?;
        (handle.0 >= 0x10000).then_some(handle)
    }

    fn resolve_setting_ptr(&self, id: usize) -> Option<(usize, bool, bool)> {
        let (ptr, wide, byte, hash, pengvin) = self.setting_handle(id)?;
        // A script cannot use a value setter on a header-only action.
        (!pengvin || hash == 0).then_some((ptr, wide, byte))
    }

    fn queue_artwork(&self, anchor: NativeArtworkAnchor) -> bool {
        let Ok(mut list) = self.artwork_anchors.lock() else {
            return false;
        };
        if !valid_rect(anchor.dest)
            || !anchor.alpha.is_finite()
            || list.iter().any(|a| a.node_ptr == anchor.node_ptr)
        {
            return false;
        }
        list.push(anchor);
        true
    }

    fn carousel_icon(&self, cell: Option<usize>, station: Option<u32>, dest: Rect, alpha: f32) -> bool {
        let Ok(handles) = self.carousel.lock() else {
            return false;
        };
        let Some(handles) = handles.as_ref() else {
            return false;
        };
        let (id, kind) = if let Some(hash) = station {
            let Some((id, bound_hash)) = handles.station else { return false };
            if hash == 0 || hash != bound_hash {
                return false;
            }
            (id, NativeArtwork::StationLogo)
        } else if let Some(id) = cell {
            (id, NativeArtwork::CarouselIcon)
        } else {
            return false;
        };
        let Some((_, r, anchor)) = handles.cells.iter().find(|c| c.0 == id) else {
            return false;
        };
        // Accept subpixel rounding of the measured image, including a partially masked edge.
        if !valid_rect(dest)
            || [dest.x - r.x, dest.y - r.y, dest.w - r.w, dest.h - r.h].iter().any(|v| v.abs() > 0.5)
        {
            return false;
        }
        self.queue_artwork(NativeArtworkAnchor { kind, alpha: alpha.clamp(0., 1.), ..*anchor })
    }

    fn drain_artwork_anchors(&self) -> Vec<NativeArtworkAnchor> {
        self.artwork_anchors
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }

    fn set_wheel_icon_ptrs(&self, qs: Option<&QuickSelectSnapshot>, sw: f32, sh: f32) {
        if let Ok(mut sc) = self.screen_size.lock() {
            *sc = (sw.max(1.0), sh.max(1.0));
        }
        if let Ok(mut anchors) = self.artwork_anchors.lock() {
            anchors.clear();
        }
        if let Some(qs) = qs {
            if let Ok(mut arr) = self.wheel_slot_icon_ptrs.lock() {
                for (i, sl) in qs.slots.iter().enumerate() {
                    arr[i] = sl.icon_node_ptr;
                }
            }
            if let Ok(mut arr) = self.wheel_med_icon_ptrs.lock() {
                for (i, m) in qs.medicine.iter().enumerate() {
                    arr[i] = m.icon_node_ptr;
                }
            }
        } else {
            if let Ok(mut arr) = self.wheel_slot_icon_ptrs.lock() {
                *arr = [0; 8];
            }
            if let Ok(mut arr) = self.wheel_med_icon_ptrs.lock() {
                *arr = [0; 2];
            }
        }
    }

    fn clear_setting_ptrs(&self) {
        if let Ok(mut table) = self.settings_item_ptrs.lock() {
            table.clear();
        }
    }

    fn push_action(&self, action: LuauAction) {
        if let Ok(mut list) = self.actions.lock() {
            list.push(action);
        }
    }

    fn drain_actions(&self) -> Vec<LuauAction> {
        self.actions
            .lock()
            .map(|mut list| std::mem::take(&mut *list))
            .unwrap_or_default()
    }

    fn with_overlay<R>(&self, f: impl FnOnce(&Overlay) -> R) -> Option<R> {
        let addr = self.overlay_ptr.load(Ordering::Acquire);
        if addr == 0 {
            return None;
        }
        let ptr = addr as *const Overlay;
        // SAFETY: `OverlayGuard` guarantees `addr` is only non-zero during the synchronous
        // `overlay()` call and is unconditionally cleared in `Drop`.
        Some(f(unsafe { &*ptr }))
    }

    fn resolve_pack_image(&self, rel_path: &str) -> Option<String> {
        if rel_path.is_empty() || rel_path.contains('\0') || rel_path.contains("..") {
            return None;
        }
        let rel = Path::new(rel_path);
        if rel.is_absolute() {
            return None;
        }
        let base = self.pack_dir.lock().ok()?;
        let base_canon = base.canonicalize().ok()?;
        let candidate = base_canon.join(rel).canonicalize().ok()?;
        if !candidate.starts_with(&base_canon) || !candidate.is_file() {
            return None;
        }
        Some(candidate.to_string_lossy().into_owned())
    }
}

struct OverlayGuard<'a> {
    surface: &'a Overlay<'a>,
    state: &'a ScopedDrawState,
}

impl<'a> OverlayGuard<'a> {
    fn enter(
        state: &'a ScopedDrawState,
        surface: &'a Overlay<'a>,
        fonts: Option<&'a mut CustomFontCache>,
        atlas: &'a mut SvgAtlasCache,
    ) -> Self {
        state.drain_canvases(surface);
        state.clip_depth.store(0, Ordering::Release);
        state
            .overlay_ptr
            .store(surface as *const Overlay as usize, Ordering::Release);
        let f_addr = fonts.map_or(0, |f| f as *mut CustomFontCache as usize);
        state.fonts_ptr.store(f_addr, Ordering::Release);
        state.atlas_ptr.store(atlas as *mut SvgAtlasCache as usize, Ordering::Release);
        Self { state, surface }
    }
}

impl Drop for OverlayGuard<'_> {
    fn drop(&mut self) {
        self.state.atlas_ptr.store(0, Ordering::Release);
        self.state.fonts_ptr.store(0, Ordering::Release);
        self.state.overlay_ptr.store(0, Ordering::Release);
        for _ in 0..self.state.clip_depth.swap(0, Ordering::AcqRel) {
            self.surface.pop_clip();
        }
    }
}

#[derive(Default)]
struct RenderHooks {
    vehicle_menu: bool,
    wheel: bool,
    hud: bool,
    radio: bool,
    minimap: bool,
    prompts: bool,
    pause: bool,
    game: bool,
    help: bool,
    saveload: bool,
    alert: bool,
    photo: bool,
    settings: bool,
    pengvin: bool,
    transition: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct MinimapViewContext {
    pub rect: Rect,
    pub active: bool,
    pub expanded: bool,
}

enum ViewContext<'a> {
    VehicleMenu(&'a VehicleMenuSnapshot, &'a RadioSnapshot),
    Minimap(MinimapViewContext),
    Pause(&'a PauseViewContext<'a>),
    Help(HelpSnapshot),
    SaveLoad(SaveLoadSnapshot),
    Alert(&'a AlertModalSnapshot),
    Photo(PhotoTelemetrySnapshot, bool),
    Settings(&'a SettingsSnapshot),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuKeys {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub enter: bool,
    pub back: bool,
    pub tab_prev: bool,
    pub tab_next: bool,
    pub delete: bool,
    pub r: bool,
    pub f8: bool,
}

impl MenuKeys {
    fn table(self, lua: &Lua) -> mlua::Result<Table> {
        let keys = lua.create_table()?;
        keys.set("up", self.up)?;
        keys.set("down", self.down)?;
        keys.set("left", self.left)?;
        keys.set("right", self.right)?;
        keys.set("enter", self.enter)?;
        keys.set("back", self.back)?;
        keys.set("tab_prev", self.tab_prev)?;
        keys.set("tab_next", self.tab_next)?;
        keys.set("delete", self.delete)?;
        keys.set("r", self.r)?;
        keys.set("f8", self.f8)?;
        keys.set_readonly(true);
        Ok(keys)
    }
}

/// Owned for the frame so every hook sees the same layout and pinned stations.
#[derive(Default)]
struct FrameWidgets {
    keys: MenuKeys,
    layout: Arc<HudLayout>,
    radio_open: bool,
    radio_session: u32,
    favorites: Vec<u32>,
}

pub struct LuauRuntime {
    widgets: FrameWidgets,
    lua: Option<Lua>,
    draw_state: Arc<ScopedDrawState>,
    interrupt_ticks: Arc<AtomicU32>,
    loaded_pack_id: String,
    loaded_generation: u64,
    hooks: RenderHooks,
    pub wheel_accepted: bool,
    pub wheel_color_icons: bool,
    pub game_capture_zone: Option<Rect>,
    pub photo_capture_zone: Option<[f32; 4]>,
    last_error: Option<String>,
    last_reported_error: Option<String>,
    frames_rendered: u64,
}

impl Default for LuauRuntime {
    fn default() -> Self {
        Self {
            widgets: FrameWidgets::default(),
            lua: None,
            draw_state: Arc::new(ScopedDrawState::new()),
            interrupt_ticks: Arc::new(AtomicU32::new(0)),
            loaded_pack_id: String::new(),
            loaded_generation: 0,
            hooks: RenderHooks::default(),
            wheel_accepted: false,
            wheel_color_icons: false,
            game_capture_zone: None,
            photo_capture_zone: None,
            last_error: None,
            last_reported_error: None,
            frames_rendered: 0,
        }
    }
}

impl LuauRuntime {
    pub fn keys(&self) -> MenuKeys {
        self.widgets.keys
    }

    pub fn set_keys(&mut self, keys: MenuKeys) {
        self.widgets.keys = keys;
    }

    pub fn prewarm_canvas_image(&self, ov: &Overlay, rel_path: &str) -> bool {
        self.draw_state.get_or_load_canvas_image(ov, rel_path).is_some()
    }

    pub fn has_wheel_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.wheel
    }

    pub fn has_hud_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.hud
    }

    pub fn set_frame_widgets(&mut self, layout: Arc<HudLayout>, panel: &RadioPanel) {
        self.widgets.layout = layout;
        self.widgets.radio_open = panel.open;
        self.widgets.radio_session = panel.session;
        self.widgets.favorites.clear();
        self.widgets.favorites.extend_from_slice(panel.favorites());
    }

    pub fn has_radio_hook(&self) -> bool {
        self.hooks.radio
    }

    pub fn has_minimap_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.minimap
    }

    pub fn has_prompts_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.prompts
    }

    pub fn has_pause_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.pause
    }

    pub fn has_game_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.game
    }

    pub fn has_help_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.help
    }

    pub fn has_alert_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.alert
    }

    pub fn has_saveload_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.saveload
    }

    pub fn has_photo_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.photo
    }

    #[allow(dead_code)] // Host routing lands separately.
    pub fn has_pengvin_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.pengvin
    }

    pub fn has_settings_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.settings
    }

    pub fn has_transition_hook(&self) -> bool {
        self.lua.is_some() && self.hooks.transition
    }

    pub fn wheel_fx(&self) -> WheelFxConfig {
        self.draw_state
            .wheel_fx
            .lock()
            .map(|g| *g)
            .unwrap_or_default()
    }

    pub fn status(&self) -> LuauStatus {
        LuauStatus {
            pack_id: self.loaded_pack_id.clone(),
            loaded: self.lua.is_some(),
            has_wheel_hook: self.hooks.wheel,
            has_hud_hook: self.hooks.hud,
            has_radio_hook: self.hooks.radio,
            has_minimap_hook: self.hooks.minimap,
            has_prompts_hook: self.hooks.prompts,
            has_pause_hook: self.hooks.pause,
            has_game_hook: self.hooks.game,
            has_help_hook: self.hooks.help,
            has_saveload_hook: self.hooks.saveload,
            has_alert_hook: self.hooks.alert,
            has_photo_hook: self.hooks.photo,
            has_settings_hook: self.hooks.settings,
            has_pengvin_hook: self.has_pengvin_hook(),
            has_transition_hook: self.has_transition_hook(),
            pending_canvases: self.draw_state.pending_destroy_canvases.lock()
                .unwrap_or_else(|err| err.into_inner()).len(),
            frames_rendered: self.frames_rendered,
            last_error: self.last_error.clone(),
        }
    }

    /// Returns a newly encountered script error once (for logging/toast without spamming).
    pub fn take_new_error(&mut self) -> Option<String> {
        if self.last_error != self.last_reported_error {
            self.last_reported_error = self.last_error.clone();
            return self.last_error.clone();
        }
        None
    }

    pub fn needs_load(&self, pack_id: &str, generation: u64) -> bool {
        self.loaded_pack_id != pack_id || self.loaded_generation != generation
    }

    /// Loads or reloads the active pack's `ui.luau` script when `(pack_id, generation)` changes.
    pub fn load_pack(
        &mut self,
        pack_id: &str,
        pack_dir: &Path,
        generation: u64,
        source: Option<&str>,
    ) {
        if !self.needs_load(pack_id, generation) {
            return;
        }
        self.loaded_pack_id = pack_id.to_owned();
        self.loaded_generation = generation;
        self.hooks = RenderHooks::default();
        self.wheel_accepted = false;
        self.game_capture_zone = None;
        self.photo_capture_zone = None;
        self.last_error = None;
        self.frames_rendered = 0;
        let _ = self.draw_state.drain_actions();
        self.draw_state.clear_setting_ptrs();
        self.draw_state.release_canvas_images(None);
        if let Ok(mut fx) = self.draw_state.wheel_fx.lock() {
            *fx = WheelFxConfig::default();
        }
        if let Ok(mut dir) = self.draw_state.pack_dir.lock() {
            *dir = pack_dir.to_path_buf();
        }

        let Some(src) = source.filter(|s| !s.trim().is_empty()) else {
            self.lua = None;
            return;
        };

        match self.init_vm(src) {
            Ok((lua, hooks)) => {
                self.lua = Some(lua);
                self.hooks = hooks;
            }
            Err(err) => {
                self.lua = None;
                self.last_error = Some(err);
            }
        }
    }

    fn init_vm(&self, source: &str) -> Result<(Lua, RenderHooks), String> {
        let stdlib = StdLib::MATH | StdLib::STRING | StdLib::TABLE | StdLib::UTF8 | StdLib::BIT;
        let lua = Lua::new_with(stdlib, LuaOptions::default())
            .map_err(|e| format!("luau init: {e}"))?;
        let _ = lua.set_memory_limit(MEMORY_LIMIT_BYTES);

        let ticks = Arc::clone(&self.interrupt_ticks);
        lua.set_interrupt(move |_| {
            let n = ticks.fetch_add(1, Ordering::Relaxed);
            if n >= FRAME_INTERRUPT_BUDGET {
                Err(mlua::Error::RuntimeError(
                    "Luau frame instruction budget exceeded".into(),
                ))
            } else {
                Ok(mlua::VmState::Continue)
            }
        });

        install_viui_api(&lua, Arc::clone(&self.draw_state))
            .map_err(|e| format!("luau api: {e}"))?;

        lua.sandbox(true).map_err(|e| format!("luau sandbox: {e}"))?;

        self.interrupt_ticks.store(0, Ordering::Relaxed);
        lua.load(source)
            .set_mode(mlua::ChunkMode::Text)
            .set_name("ui.luau")
            .exec()
            .map_err(|e| format!("luau exec: {e}"))?;

        let globals = lua.globals();
        let has_hook = |name: &str| {
            globals
                .get::<Value>(name)
                .map(|v| matches!(v, Value::Function(_)))
                .map_err(|e| format!("luau hook {name}: {e}"))
        };
        let hooks = RenderHooks {
            wheel: has_hook("on_render_wheel")?,
            vehicle_menu: has_hook("on_render_vehicle_menu")?,
            hud: has_hook("on_render_hud")?,
            radio: has_hook("on_render_radio")?,
            minimap: has_hook("on_render_minimap")?,
            prompts: has_hook("on_render_prompts")?,
            pause: has_hook("on_render_pause")?,
            game: has_hook("on_render_game")?,
            help: has_hook("on_render_help")?,
            saveload: has_hook("on_render_saveload")?,
            alert: has_hook("on_render_alert")?,
            photo: has_hook("on_render_photo")?,
            settings: has_hook("on_render_settings")?,
            pengvin: has_hook("on_render_pengvin")?,
            transition: has_hook("on_render_transition")?,
        };
        Ok((lua, hooks))
    }

    /// The engine owns navigation. Accept artwork and validated direct commands together.
    #[allow(clippy::too_many_arguments)]
    pub fn render_vehicle_menu(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        menu: &VehicleMenuSnapshot,
        radio: &RadioSnapshot,
    ) -> Option<(Vec<NativeArtworkAnchor>, Vec<LuauAction>)> {
        if !self.hooks.vehicle_menu {
            return None;
        }
        self.draw_state.set_wheel_icon_ptrs(None, surface.width, surface.height);
        let previous_fx = self.wheel_fx();
        let (accepted, actions) = self.call_render_hook_ex(
            "on_render_vehicle_menu",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            false,
            theme,
            None,
            None,
            None,
            None,
            Some(radio),
            None,
            Some(ViewContext::VehicleMenu(menu, radio)),
        );
        *self.draw_state.carousel.lock().ok()? = None;
        let anchors = self.draw_state.drain_artwork_anchors();
        if !accepted {
            return None;
        }
        // Only accept main-page navigation against this snapshot.
        // Reject the whole batch visibly instead of applying an arbitrary subset.
        for action in &actions {
            let allowed = match action {
                LuauAction::VehicleMenu(a @ MenuAction::Select(_, Some(_))) =>
                    menu.selection_station(*a, radio).is_some(),
                LuauAction::VehicleMenu(a) => menu.allows(*a),
                LuauAction::VehicleCmd(_) | LuauAction::RadioToggle |
                LuauAction::RadioToggleFavorite(_) | LuauAction::RadioClose => true,
                LuauAction::RadioCommand(RadioCommand::TuneStation { hash, index }) =>
                    radio.stations.iter().any(|s| s.hash == *hash && index.is_none_or(|i| s.index == i)),
                LuauAction::RadioCommand(_) => true,
                LuauAction::TuneRadio(i) => *i < radio.stations.len(),
                _ => false,
            };
            if !allowed {
                if let Ok(mut fx) = self.draw_state.wheel_fx.lock() {
                    *fx = previous_fx;
                }
                self.last_error = Some(format!("on_render_vehicle_menu rejected action {action:?}"));
                return None;
            }
        }
        Some((anchors, actions))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_wheel(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        left_pressed: bool,
        theme: &ResolvedTheme,
        qs: &QuickSelectSnapshot,
        prompts: &PromptsBarSnapshot,
        hud: &HudTelemetrySnapshot,
        radio: &RadioSnapshot,
        vehicle: &VehicleSnapshot,
        wheel_color_icons: bool,
    ) -> (bool, Vec<LuauAction>, Vec<NativeArtworkAnchor>) {
        self.wheel_color_icons = wheel_color_icons;
        self.draw_state
            .set_wheel_icon_ptrs(Some(qs), surface.width, surface.height);
        let (handled, actions) = self.call_render_hook_ex(
            "on_render_wheel",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            left_pressed,
            theme,
            Some(qs),
            Some(prompts),
            Some(hud),
            None,
            Some(radio),
            Some(vehicle),
            None,
        );
        self.wheel_accepted = handled;
        let anchors = self.draw_state.drain_artwork_anchors();
        self.draw_state.set_wheel_icon_ptrs(None, surface.width, surface.height);
        (handled, actions, anchors)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_hud(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        hud: &HudTelemetrySnapshot,
        hud_mode: &str,
        radio: &RadioSnapshot,
        vehicle: &VehicleSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        self.call_render_hook_ex(
            "on_render_hud",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            false,
            theme,
            None,
            None,
            Some(hud),
            Some(hud_mode),
            Some(radio),
            Some(vehicle),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_radio(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        radio: &RadioSnapshot,
        vehicle: &VehicleSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        let (handled, actions) = self.call_render_hook_ex(
            "on_render_radio", surface, Some(fonts), atlas, timing, pointer, false, theme,
            None, None, None, None, Some(radio), Some(vehicle), None,
        );
        // A declined frame belongs entirely to the Rust panel, including input.
        (handled, if handled { actions } else { Vec::new() })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_minimap(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        map: MinimapViewContext,
    ) -> (bool, Vec<LuauAction>) {
        self.call_render_hook_ex(
            "on_render_minimap",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            false,
            theme,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(ViewContext::Minimap(map)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_prompts(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        prompts: &PromptsBarSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        self.call_render_hook_ex(
            "on_render_prompts",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            false,
            theme,
            None,
            Some(prompts),
            None,
            None,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_pause(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        pause_ctx: &PauseViewContext<'_>,
        hud: &HudTelemetrySnapshot,
        radio: &RadioSnapshot,
        vehicle: &VehicleSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        self.call_render_hook_ex(
            "on_render_pause",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            pointer.left_pressed,
            theme,
            None,
            None,
            Some(hud),
            None,
            Some(radio),
            Some(vehicle),
            Some(ViewContext::Pause(pause_ctx)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_game(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        pause_ctx: &PauseViewContext<'_>,
        hud: &HudTelemetrySnapshot,
        radio: &RadioSnapshot,
        vehicle: &VehicleSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        self.game_capture_zone = None;
        self.call_render_hook_ex(
            "on_render_game",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            pointer.left_pressed,
            theme,
            None,
            None,
            Some(hud),
            None,
            Some(radio),
            Some(vehicle),
            Some(ViewContext::Pause(pause_ctx)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_help(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        help: HelpSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        self.call_render_hook_ex(
            "on_render_help",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            pointer.left_pressed,
            theme,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(ViewContext::Help(help)),
        )
    }

    pub fn drain_canvases(&self, surface: &Overlay) {
        self.draw_state.drain_canvases(surface);
    }

    /// Optional pack-local dismissal. No drawing or native actions are authorized here.
    pub fn dismiss_saveload_confirm(&mut self) -> Result<bool, ()> {
        self.saveload_modal_hook("on_saveload_dismiss_confirm")
    }

    pub fn saveload_has_confirm(&mut self) -> Result<bool, ()> {
        self.saveload_modal_hook("on_saveload_has_confirm")
    }

    fn saveload_modal_hook(&mut self, name: &str) -> Result<bool, ()> {
        let Some(lua) = self.lua.as_ref().filter(|_| self.has_saveload_hook()) else {
            return Ok(false);
        };
        self.interrupt_ticks.store(0, Ordering::Relaxed);
        let previous_fx = self.wheel_fx();
        let result = lua.globals().get::<Option<Function>>(name)
            .and_then(|hook| match hook {
                Some(f) => f.call::<Value>(()).map(|result| matches!(result, Value::Boolean(true))),
                None => Ok(false),
            });
        self.draw_state.drain_actions();
        self.draw_state.drain_artwork_anchors();
        if let Ok(mut fx) = self.draw_state.wheel_fx.lock() {
            *fx = previous_fx;
        }
        result.map_err(|err| {
            self.last_error = Some(format!("{name}: {err}"));
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_saveload(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        saveload: SaveLoadSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        self.call_render_hook_ex(
            "on_render_saveload",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            pointer.left_pressed,
            theme,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(ViewContext::SaveLoad(saveload)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_alert(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        alert: &AlertModalSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        if !alert.can_render() {
            return (false, Vec::new());
        }
        self.call_render_hook_ex(
            "on_render_alert",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            pointer.left_pressed,
            theme,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(ViewContext::Alert(alert)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_photo(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        photo: PhotoTelemetrySnapshot,
    ) -> (bool, Vec<LuauAction>) {
        let reset_interaction = self.photo_capture_zone.take().is_none();
        if let Ok(mut zone) = self.draw_state.photo_capture_zone.lock() {
            *zone = None;
        }
        let result = self.call_render_hook_ex(
            "on_render_photo",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            pointer.left_pressed,
            theme,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(ViewContext::Photo(photo, reset_interaction)),
        );
        if result.0 && let Ok(zone) = self.draw_state.photo_capture_zone.lock() {
            self.photo_capture_zone = *zone;
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_settings(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        settings: &SettingsSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        self.call_render_hook_ex(
            "on_render_settings",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            pointer.left_pressed,
            theme,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(ViewContext::Settings(settings)),
        )
    }

    #[allow(dead_code)] // Host routing lands separately.
    #[allow(clippy::too_many_arguments)]
    pub fn render_pengvin(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        settings: &SettingsSnapshot,
    ) -> (bool, Vec<LuauAction>) {
        self.call_render_hook_ex(
            "on_render_pengvin",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            pointer.left_pressed,
            theme,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(ViewContext::Settings(settings)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_transition(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
    ) -> bool {
        if !self.has_transition_hook() {
            return false;
        }
        let (handled, _) = self.call_render_hook_ex(
            "on_render_transition",
            surface,
            Some(fonts),
            atlas,
            timing,
            pointer,
            false,
            theme,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        handled
    }

    #[allow(clippy::too_many_arguments)]
    fn call_render_hook_ex(
        &mut self,
        hook_name: &str,
        surface: &Overlay,
        fonts: Option<&mut CustomFontCache>,
        atlas: &mut SvgAtlasCache,
        timing: FrameTiming,
        pointer: PointerFrame,
        left_pressed: bool,
        theme: &ResolvedTheme,
        qs: Option<&QuickSelectSnapshot>,
        prompts: Option<&PromptsBarSnapshot>,
        hud: Option<&HudTelemetrySnapshot>,
        hud_mode: Option<&str>,
        radio: Option<&RadioSnapshot>,
        vehicle: Option<&VehicleSnapshot>,
        view: Option<ViewContext<'_>>,
    ) -> (bool, Vec<LuauAction>) {
        let Some(ref lua) = self.lua else {
            return (false, Vec::new());
        };
        let Ok(func) = lua.globals().get::<Function>(hook_name) else {
            return (false, Vec::new());
        };

        self.interrupt_ticks.store(0, Ordering::Relaxed);
        let _ = self.draw_state.drain_actions();
        self.draw_state.clear_setting_ptrs();

        let ctx = match build_ctx_table(
            lua,
            surface.width,
            surface.height,
            timing,
            pointer,
            left_pressed,
            theme,
            qs,
            prompts,
            hud,
            hud_mode,
            radio,
            vehicle,
            &self.widgets,
        ) {
            Ok(t) => t,
            Err(e) => {
                self.last_error = Some(format!("{hook_name} ctx: {e}"));
                return (false, Vec::new());
            }
        };
        if qs.is_some()
            && let Ok(wt) = ctx.get::<Table>("wheel")
        {
            let _ = wt.set("color_icons", self.wheel_color_icons);
        }

        let attached = match view {
            Some(ViewContext::VehicleMenu(menu,radio)) => attach_vehicle_menu(
                lua, &ctx, menu, radio, surface.width, surface.height, &self.draw_state),
            Some(ViewContext::Minimap(map)) => attach_minimap_table(lua, &ctx, map),
            Some(ViewContext::Pause(pctx)) => attach_pause_table(lua, &ctx, pctx),
            Some(ViewContext::Help(snap)) => attach_help_table(lua, &ctx, snap),
            Some(ViewContext::Alert(snap)) => attach_alert_table(lua, &ctx, snap),
            Some(ViewContext::SaveLoad(snap)) => attach_saveload_table(lua, &ctx, snap),
            Some(ViewContext::Photo(snap, reset)) => ctx.set("photo_reset", reset)
                .and_then(|()| attach_photo_table(lua, &ctx, snap)),
            Some(ViewContext::Settings(snap)) => {
                attach_settings_table(lua, &ctx, snap, &self.draw_state)
            }
            None => Ok(()),
        };
        if let Err(e) = attached {
            self.last_error = Some(format!("{hook_name} ctx: {e}"));
            self.draw_state.clear_setting_ptrs();
            return (false, Vec::new());
        }

        let previous_fx = self.wheel_fx();
        let result = {
            let _guard = OverlayGuard::enter(&self.draw_state, surface, fonts, atlas);
            if hook_name == "on_render_game" {
                func.call::<(Value, Value)>(ctx).map(|(handled, zone)| {
                    if matches!(handled, Value::Boolean(true))
                        && let Value::Table(rect) = zone
                        && rect.raw_len() == 4
                        && let Ok(bounds) = lua.unpack::<[f32; 4]>(Value::Table(rect))
                        && bounds.iter().all(|v| v.is_finite())
                        && bounds[2] > 0.0
                        && bounds[3] > 0.0
                    {
                        self.game_capture_zone = Some(Rect::from_array(bounds));
                    }
                    handled
                })
            } else {
                func.call::<Value>(ctx)
            }
        };

        let mut actions = self.draw_state.drain_actions();
        self.draw_state.clear_setting_ptrs();
        // A hook owns this frame only on literal true. Never pass a declined
        // hook's effects to the renderer that takes over the same interaction.
        if matches!(result, Ok(Value::Boolean(true))) {
            actions.retain(|action| match action {
                LuauAction::RadioCommand(RadioCommand::Library(cmd)) => radio.is_some_and(|r| r.accepts(cmd)),
                _ => true,
            });
            self.frames_rendered = self.frames_rendered.saturating_add(1);
            return (true, actions);
        }
        if let Err(e) = result {
            self.last_error = Some(format!("{hook_name}: {e}"));
        }
        self.draw_state.drain_artwork_anchors();
        if let Ok(mut zone) = self.draw_state.photo_capture_zone.lock() {
            *zone = None;
        }
        if let Ok(mut fx) = self.draw_state.wheel_fx.lock() {
            *fx = previous_fx;
        }
        (false, Vec::new())
    }
}

fn color_to_lua(lua: &Lua, c: ColorRgba) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.raw_set(1, c.r)?;
    t.raw_set(2, c.g)?;
    t.raw_set(3, c.b)?;
    t.raw_set(4, c.a)?;
    Ok(t)
}

fn read_color(val: Option<Value>, default: [f32; 4]) -> [f32; 4] {
    let Some(Value::Table(t)) = val else {
        return default;
    };
    let r = t.raw_get::<f32>(1).unwrap_or(default[0]);
    let g = t.raw_get::<f32>(2).unwrap_or(default[1]);
    let b = t.raw_get::<f32>(3).unwrap_or(default[2]);
    let a = t.raw_get::<f32>(4).unwrap_or(default[3]);
    [r, g, b, a]
}

fn library_command(action: &str, args: &[Value]) -> Option<LibraryCommand> {
    use LibraryCommand::*;
    fn string(v: &Value, limit: usize) -> Option<String> {
        let Value::String(s) = v else { return None };
        if s.as_bytes().len() > limit {
            return None;
        }
        let s = s.to_str().ok()?;
        (!s.trim().is_empty() && !s.chars().any(char::is_control)).then(|| s.to_string())
    }
    let id = |v: &Value| string(v, 64);
    let pos = |v: &Value| radio_uint(v.clone())?.checked_sub(1).map(|i| i as usize);
    Some(match (action, args) {
        ("radio_toggle_song_favorite", []) => Favorite,
        ("radio_play_song", [v]) => Song(id(v)?),
        ("radio_playlist_create", [n]) => Create(string(n, 96)?),
        ("radio_playlist_rename", [v, n]) => Rename(id(v)?, string(n, 96)?),
        ("radio_playlist_add", [v, t]) => Add(id(v)?, id(t)?),
        ("radio_playlist_remove", [v, i]) => Remove(id(v)?, pos(i)?),
        ("radio_playlist_move", [v, i, j]) => Move(id(v)?, pos(i)?, pos(j)?),
        ("radio_playlist_play", [v, i]) => Play(id(v)?, pos(i)?),
        ("radio_playlist_stop", []) => Stop,
        ("radio_playlist_repeat", [v]) => Repeat(match id(v)?.as_str() {
            "off" => RepeatMode::Off,
            "one" => RepeatMode::One,
            "all" => RepeatMode::All,
            _ => return None,
        }),
        ("radio_playlist_shuffle", [Value::Boolean(enabled)]) => Shuffle(*enabled),
        _ => return None,
    })
}

fn set_radio_library(lua: &Lua, rt: &Table, r: &RadioSnapshot) -> mlua::Result<()> {
    let lib = &r.library;
    let row = |t: &Track, favorite: bool| -> mlua::Result<Table> {
        let row = lua.create_table()?;
        if !t.id.is_empty() {
            row.set("id", t.id.as_str())?;
        }
        row.set("station_hash", t.station_hash)?;
        row.set("category_hash", t.category_hash)?;
        row.set("track_sound_hash", t.track_sound_hash)?;
        row.set("artist", t.artist.as_str())?;
        row.set("title", t.title.as_str())?;
        row.set("duration_s", t.duration_s)?;
        row.set("is_favorite", favorite)?;
        row.set_readonly(true);
        Ok(row)
    };
    let current = r.current_song().unwrap_or_else(|| Track {
        station_hash: r.active_hash,
        category_hash: r.current_track_category_hash,
        track_sound_hash: r.track_sound_hash,
        title: r.current_track_title.clone(),
        artist: r.current_track_artist.clone(),
        duration_s: r.track_duration_s,
        ..Default::default()
    });
    rt.set(
        "current_track",
        row(&current, lib.favorites.contains(&current.id))?,
    )?;
    let favorites = lua.create_table()?;
    for (i, id) in lib.favorites.iter().enumerate() {
        let missing = Track {
            id: id.clone(),
            ..Default::default()
        };
        favorites.raw_set(i + 1, row(lib.track(id).unwrap_or(&missing), true)?)?;
    }
    favorites.set_readonly(true);
    rt.set("song_favorites", favorites)?;
    let playlists = lua.create_table()?;
    for (i, p) in lib.playlists.iter().enumerate() {
        let entry = lua.create_table()?;
        entry.set("id", p.id.as_str())?;
        entry.set("name", p.name.as_str())?;
        entry.set("repeat", p.repeat.name())?;
        entry.set("shuffle", p.shuffle)?;
        let ids = lua.create_sequence_from(p.tracks.iter().map(String::as_str))?;
        ids.set_readonly(true);
        entry.set("track_ids", ids)?;
        entry.set_readonly(true);
        playlists.raw_set(i + 1, entry)?;
    }
    playlists.set_readonly(true);
    rt.set("playlists", playlists)?;
    rt.set("playlist_id", r.playlist_id.as_deref())?;
    rt.set("playlist_position", r.playlist_position)?;
    rt.set("playback_state", r.playback_state())
}


fn radio_uint(value: Value) -> Option<u32> {
    match value {
        Value::Integer(n) => u32::try_from(n).ok(),
        Value::Number(n) if n.fract() == 0.0 && (0.0..=u32::MAX as f64).contains(&n) => Some(n as u32),
        _ => None,
    }
}

/// Bare hashes use the same eight hex digits as ctx.radio.active_hex.
/// Prefixes also allow short hashes without mistaking short slugs for numbers.
fn radio_key(value: Value, name: Option<String>) -> Option<(u32, String)> {
    let hash = match value {
        Value::Integer(_) | Value::Number(_) => radio_uint(value)?,
        Value::String(s) => {
            let text = s.to_str().ok()?.trim().to_ascii_lowercase();
            let digits = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("st_"))
                .or_else(|| (text.len() == 8).then_some(text.as_str()));
            if let Some(hash) = digits.and_then(|s| u32::from_str_radix(s, 16).ok()) {
                hash
            } else {
                return (!text.is_empty()).then_some((0, text));
            }
        }
        _ => return None,
    };
    Some((hash, name.unwrap_or_default()))
}

fn install_viui_api(lua: &Lua, state: Arc<ScopedDrawState>) -> mlua::Result<()> {
    let viui = lua.create_table()?;
    let draw = lua.create_table()?;
    let assets = lua.create_table()?;
    {
        let st = Arc::clone(&state);
        assets.set(
            "has_icon",
            lua.create_function(move |_, id: String| {
                Ok(st.with_atlas(|atlas| atlas.has_icon(&id)))
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        assets.set(
            "has_radio_logo",
            lua.create_function(move |_, (key, name): (Value, Option<String>)| {
                Ok(radio_key(key, name).is_some_and(|(hash, name)| {
                    let native = st.carousel.lock().ok().is_some_and(|handles| {
                        handles.as_ref().and_then(|h| h.station)
                            .is_some_and(|(_, key)| hash != 0 && key == hash)
                    });
                    native || st.with_atlas(|atlas| atlas.has_radio_logo(hash, &name))
                }))
            })?,
        )?;
    }
    for (method, is_icon) in [("icon", true), ("svg", false)] {
        let st = Arc::clone(&state);
        draw.set(
            method,
            lua.create_function(
                move |_, (id, x, y, w, h, tint): (String, f32, f32, f32, f32, Option<Value>)| {
                    let color = read_color(tint, [1.0; 4]);
                    Ok(st.draw_asset(|ov, atlas| {
                        if is_icon {
                            atlas.draw_icon(ov, &id, x, y, w, h, color)
                        } else {
                            atlas.draw_svg(ov, &id, x, y, w, h, color)
                        }
                    }))
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "carousel_icon",
            lua.create_function(move |_, (id, x, y, w, h, alpha): (i64, f32, f32, f32, f32, Option<f32>)| {
                Ok(st.carousel_icon(usize::try_from(id).ok(), None, Rect::new(x, y, w, h), alpha.unwrap_or(1.)))
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "radio_logo",
            lua.create_function(move |lua, mut args: mlua::MultiValue| {
                // Also accept the original (key, x, y, w, h, tint?, name?) form.
                let key = args.pop_front().unwrap_or(Value::Nil);
                let named = matches!(args.front(), Some(Value::String(_) | Value::Nil));
                let name = if named { args.pop_front() } else { args.remove(5) };
                let name = lua.unpack::<Option<String>>(name.unwrap_or(Value::Nil))?;
                let (x, y, w, h, tint): (f32, f32, f32, f32, Option<Value>) = lua.unpack_multi(args)?;
                let color = read_color(tint, [1.0; 4]);
                Ok(radio_key(key, name).is_some_and(|(hash, name)| {
                    st.carousel_icon(None, Some(hash), Rect::new(x, y, w, h), color[3])
                        || st.draw_asset(|ov, atlas| atlas.draw_radio_logo(ov, hash, &name, x, y, w, h, color))
                }))
            })?,
        )?;
    }

    {
        let st = Arc::clone(&state);
        draw.set(
            "rect",
            lua.create_function(
                move |_, (x, y, w, h, col, radius): (f32, f32, f32, f32, Option<Value>, Option<f32>)| {
                    let c = read_color(col, [0.1, 0.1, 0.1, 0.85]);
                    st.with_overlay(|ov| ov.rect(x, y, w, h, c, radius.unwrap_or(0.0)));
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "outline",
            lua.create_function(
                move |_,
                      (x, y, w, h, col, radius, thick): (
                    f32,
                    f32,
                    f32,
                    f32,
                    Option<Value>,
                    Option<f32>,
                    Option<f32>,
                )| {
                    let c = read_color(col, [0.5, 0.5, 0.5, 0.8]);
                    st.with_overlay(|ov| {
                        ov.outline(x, y, w, h, c, radius.unwrap_or(0.0), thick.unwrap_or(1.0));
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "line",
            lua.create_function(
                move |_, (x1, y1, x2, y2, col, thick): (f32, f32, f32, f32, Option<Value>, Option<f32>)| {
                    let c = read_color(col, [1.0, 1.0, 1.0, 0.8]);
                    st.with_overlay(|ov| ov.line(x1, y1, x2, y2, c, thick.unwrap_or(1.0)));
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "circle",
            lua.create_function(
                move |_, (cx, cy, r, col, thick): (f32, f32, f32, Option<Value>, Option<f32>)| {
                    let c = read_color(col, [1.0, 1.0, 1.0, 1.0]);
                    st.with_overlay(|ov| ov.circle(cx, cy, r, c, thick.unwrap_or(0.0)));
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "sector",
            lua.create_function(
                move |_, (cx, cy, r_in, r_out, a0, a1, col): (f32, f32, f32, f32, f32, f32, Option<Value>)| {
                    let color = read_color(col, [0.2, 0.8, 1.0, 0.4]);
                    st.with_overlay(|ov| {
                        let steps = 12usize;
                        let mut verts = Vec::with_capacity((steps + 1) * 2);
                        let mut indices = Vec::with_capacity(steps * 6);
                        let span = if (a1 - a0).abs() > TAU { TAU } else { a1 - a0 };
                        for s in 0..=steps {
                            let t = s as f32 / steps as f32;
                            let a = a0 + span * t;
                            let (sa, ca) = a.sin_cos();
                            verts.push(MeshVertex {
                                x: cx + ca * r_in,
                                y: cy + sa * r_in,
                                u: 0.0,
                                v: 0.0,
                                r: color[0],
                                g: color[1],
                                b: color[2],
                                a: color[3],
                            });
                            verts.push(MeshVertex {
                                x: cx + ca * r_out,
                                y: cy + sa * r_out,
                                u: 1.0,
                                v: 0.0,
                                r: color[0],
                                g: color[1],
                                b: color[2],
                                a: color[3],
                            });
                            if s < steps {
                                let base = (s * 2) as u32;
                                indices.extend_from_slice(&[
                                    base,
                                    base + 1,
                                    base + 3,
                                    base,
                                    base + 3,
                                    base + 2,
                                ]);
                            }
                        }
                        ov.draw_mesh(0, &verts, &indices);
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "text",
            lua.create_function(
                move |_,
                      (x, y, text, scale, col, align): (
                    f32,
                    f32,
                    String,
                    Option<f32>,
                    Option<Value>,
                    Option<i32>,
                )| {
                    let c = read_color(col, [1.0, 1.0, 1.0, 1.0]);
                    st.with_overlay(|ov| {
                        ov.text(x, y, &text, scale.unwrap_or(0.75), c, align.unwrap_or(0));
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "measure",
            lua.create_function(move |_, (text, scale): (String, Option<f32>)| {
                let (w, h) = st
                    .with_overlay(|ov| ov.measure(&text, scale.unwrap_or(0.75)))
                    .unwrap_or((0.0, 0.0));
                Ok((w, h))
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "image",
            lua.create_function(
                move |_,
                      (rel_path, x, y, w, h, tint): (
                    String,
                    f32,
                    f32,
                    f32,
                    f32,
                    Option<Value>,
                )| {
                    let Some(abs) = st.resolve_pack_image(&rel_path) else {
                        return Ok(false);
                    };
                    let c = read_color(tint, [1.0, 1.0, 1.0, 1.0]);
                    Ok(st
                        .with_overlay(|ov| ov.image(&abs, x, y, w, h, c))
                        .unwrap_or(false))
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "push_clip",
            lua.create_function(move |_, (x, y, w, h): (f32, f32, f32, f32)| {
                st.with_overlay(|ov| {
                    ov.push_clip(x, y, w, h);
                    st.clip_depth.fetch_add(1, Ordering::AcqRel);
                });
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "pop_clip",
            lua.create_function(move |_, ()| {
                let d = st.clip_depth.load(Ordering::Acquire);
                if d > 0 {
                    st.with_overlay(|ov| {
                        ov.pop_clip();
                        st.clip_depth.store(d - 1, Ordering::Release);
                    });
                }
                Ok(())
            })?,
        )?;
    }

    {
        let st = Arc::clone(&state);
        draw.set(
            "gradient",
            lua.create_function(
                move |_,
                      (x, y, w, h, tl, tr, br, bl): (
                    f32,
                    f32,
                    f32,
                    f32,
                    Option<Value>,
                    Option<Value>,
                    Option<Value>,
                    Option<Value>,
                )| {
                    let corners = [
                        read_color(tl, [0.0, 0.0, 0.0, 0.0]),
                        read_color(tr, [0.0, 0.0, 0.0, 0.0]),
                        read_color(br, [0.0, 0.0, 0.0, 0.0]),
                        read_color(bl, [0.0, 0.0, 0.0, 0.0]),
                    ];
                    st.with_overlay(|ov| ov.rect_gradient(x, y, w, h, &corners));
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "triangle",
            lua.create_function(
                move |_, (x0, y0, x1, y1, x2, y2, col): (f32, f32, f32, f32, f32, f32, Option<Value>)| {
                    let c = read_color(col, [1.0, 1.0, 1.0, 1.0]);
                    st.with_overlay(|ov| ov.triangle(x0, y0, x1, y1, x2, y2, c));
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "image_uv",
            lua.create_function(
                move |_,
                      (rel_path, x, y, w, h, u0, v0, u1, v1, tint): (
                    String,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    Option<Value>,
                )| {
                    let c = read_color(tint, [1.0, 1.0, 1.0, 1.0]);
                    let ok = st
                        .with_overlay(|ov| {
                            let Some((cid, _, _)) = st.get_or_load_canvas_image(ov, &rel_path)
                            else {
                                return false;
                            };
                            draw_textured_quad(ov, cid, x, y, w, h, u0, v0, u1, v1, c);
                            true
                        })
                        .unwrap_or(false);
                    Ok(ok)
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "image_3slice",
            lua.create_function(
                move |_,
                      (rel_path, x, y, w, h, slice_l_src, slice_r_src, tint): (
                    String,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    Option<Value>,
                )| {
                    let c = read_color(tint, [1.0, 1.0, 1.0, 1.0]);
                    let ok = st
                        .with_overlay(|ov| {
                            let Some((cid, iw, ih)) = st.get_or_load_canvas_image(ov, &rel_path)
                            else {
                                return false;
                            };
                            let iwf = iw as f32;
                            let ihf = ih as f32;
                            let sl = slice_l_src.clamp(0.0, iwf * 0.45);
                            let sr = slice_r_src.clamp(0.0, iwf * 0.45);
                            let scale = h / ihf;
                            let mut dl = sl * scale;
                            let mut dr = sr * scale;
                            if dl + dr > w && (dl + dr) > 0.0 {
                                let k = w / (dl + dr);
                                dl *= k;
                                dr *= k;
                            }
                            let dm = (w - dl - dr).max(0.0);
                            let ul = sl / iwf;
                            let ur = 1.0 - sr / iwf;
                            if dl > 0.0 {
                                draw_textured_quad(ov, cid, x, y, dl, h, 0.0, 0.0, ul, 1.0, c);
                            }
                            if dm > 0.0 {
                                draw_textured_quad(ov, cid, x + dl, y, dm, h, ul, 0.0, ur, 1.0, c);
                            }
                            if dr > 0.0 {
                                draw_textured_quad(
                                    ov,
                                    cid,
                                    x + dl + dm,
                                    y,
                                    dr,
                                    h,
                                    ur,
                                    0.0,
                                    1.0,
                                    1.0,
                                    c,
                                );
                            }
                            true
                        })
                        .unwrap_or(false);
                    Ok(ok)
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "image_9slice",
            lua.create_function(
                move |_,
                      (rel_path, x, y, w, h, sl, st_src, sr, sb, dst_scale, tint): (
                    String,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    f32,
                    Option<f32>,
                    Option<Value>,
                )| {
                    let c = read_color(tint, [1.0, 1.0, 1.0, 1.0]);
                    let k = dst_scale.unwrap_or(1.0).max(0.1);
                    let ok = st
                        .with_overlay(|ov| {
                            let Some((cid, iw, ih)) = st.get_or_load_canvas_image(ov, &rel_path)
                            else {
                                return false;
                            };
                            let (iwf, ihf) = (iw as f32, ih as f32);
                            let (l, r) = (sl.clamp(0.0, iwf * 0.45), sr.clamp(0.0, iwf * 0.45));
                            let (t, b) = (st_src.clamp(0.0, ihf * 0.45), sb.clamp(0.0, ihf * 0.45));
                            let (dl, dr) = ((l * k).min(w * 0.45), (r * k).min(w * 0.45));
                            let (dt, db) = ((t * k).min(h * 0.45), (b * k).min(h * 0.45));
                            let dm_x = (w - dl - dr).max(0.0);
                            let dm_y = (h - dt - db).max(0.0);
                            let xs = [x, x + dl, x + dl + dm_x, x + w];
                            let ys = [y, y + dt, y + dt + dm_y, y + h];
                            let us = [0.0, l / iwf, 1.0 - r / iwf, 1.0];
                            let vs = [0.0, t / ihf, 1.0 - b / ihf, 1.0];
                            for row in 0..3 {
                                for col in 0..3 {
                                    let qw = xs[col + 1] - xs[col];
                                    let qh = ys[row + 1] - ys[row];
                                    if qw > 0.0 && qh > 0.0 {
                                        draw_textured_quad(
                                            ov,
                                            cid,
                                            xs[col],
                                            ys[row],
                                            qw,
                                            qh,
                                            us[col],
                                            vs[row],
                                            us[col + 1],
                                            vs[row + 1],
                                            c,
                                        );
                                    }
                                }
                            }
                            true
                        })
                        .unwrap_or(false);
                    Ok(ok)
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "font_text",
            lua.create_function(
                move |_,
                      (alias, x, y, text, px_size, col, align): (
                    String,
                    f32,
                    f32,
                    String,
                    f32,
                    Option<Value>,
                    Option<i32>,
                )| {
                    let c = read_color(col, [1.0, 1.0, 1.0, 1.0]);
                    let color = ColorRgba::new(c[0], c[1], c[2], c[3]);
                    let al = align.unwrap_or(0);
                    st.with_overlay(|ov| {
                        let drew = st
                            .with_fonts(|fc| {
                                fc.draw_text_aligned(ov, &format!("luau:{alias}"), x, y, &text, px_size, color, al);
                            })
                            .is_some();
                        if !drew {
                            ov.text(x, y, &text, (px_size / 18.0).clamp(0.45, 4.0), c, al);
                        }
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "font_measure",
            lua.create_function(move |_, (alias, text, px_size): (String, String, f32)| {
                let (w, h) = st
                    .with_overlay(|ov| {
                        st.with_fonts(|fc| fc.measure_named(ov, &format!("luau:{alias}"), &text, px_size))
                            .unwrap_or_else(|| ov.measure(&text, (px_size / 18.0).clamp(0.45, 4.0)))
                    })
                    .unwrap_or((0.0, 0.0));
                Ok((w, h))
            })?,
        )?;
    }

    {
        let st = Arc::clone(&state);
        draw.set(
            "wheel_icon",
            lua.create_function(
                move |_, (slot_idx_1based, x, y, w, h, alpha): (usize, f32, f32, f32, f32, Option<f32>)| {
                    let Some(idx) = slot_idx_1based.checked_sub(1).filter(|&i| i < 8) else {
                        return Ok(false);
                    };
                    let ptr = st
                        .wheel_slot_icon_ptrs
                        .lock()
                        .map(|a| a[idx])
                        .unwrap_or(0);
                    if ptr < 0x10000 {
                        return Ok(false);
                    }
                    let (sw, sh) = st.screen_size.lock().map(|g| *g).unwrap_or((1280.0, 720.0));
                    Ok(st.queue_artwork(NativeArtworkAnchor {
                        kind: NativeArtwork::WheelIcon,
                        generation: 0, // Stamped by the owning wheel frame on acceptance.
                        node_ptr: ptr,
                        expected_texture: None,
                        keep_native_transform: false,
                        dest: Rect::new(x/sw, y/sh, w/sw, h/sh),
                        alpha: alpha.unwrap_or(1.0).clamp(0.0, 1.0),
                    }))
                },
            )?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        draw.set(
            "medicine_icon",
            lua.create_function(
                move |_, (med_idx_1based, x, y, w, h, alpha): (usize, f32, f32, f32, f32, Option<f32>)| {
                    let Some(idx) = med_idx_1based.checked_sub(1).filter(|&i| i < 2) else {
                        return Ok(false);
                    };
                    let ptr = st
                        .wheel_med_icon_ptrs
                        .lock()
                        .map(|a| a[idx])
                        .unwrap_or(0);
                    if ptr < 0x10000 {
                        return Ok(false);
                    }
                    let (sw, sh) = st.screen_size.lock().map(|g| *g).unwrap_or((1280.0, 720.0));
                    Ok(st.queue_artwork(NativeArtworkAnchor {
                        kind: NativeArtwork::WheelIcon,
                        generation: 0, // Stamped by the owning wheel frame on acceptance.
                        node_ptr: ptr,
                        expected_texture: None,
                        keep_native_transform: false,
                        dest: Rect::new(x/sw, y/sh, w/sw, h/sh),
                        alpha: alpha.unwrap_or(1.0).clamp(0.0, 1.0),
                    }))
                },
            )?,
        )?;
    }

    let fonts_api = lua.create_table()?;
    {
        let st = Arc::clone(&state);
        fonts_api.set(
            "load",
            lua.create_function(move |_, (alias, rel_path): (String, String)| {
                if alias.is_empty() || alias.len() > 64 {
                    return Ok(false);
                }
                let already = st.with_fonts(|fc| fc.has_named_font(&format!("luau:{alias}"))).unwrap_or(false);
                if already {
                    return Ok(true);
                }
                let Some(abs) = st.resolve_pack_image(&rel_path) else {
                    return Ok(false);
                };
                let Ok(bytes) = std::fs::read(&abs) else {
                    return Ok(false);
                };
                Ok(st
                    .with_fonts(|fc| fc.load_named_font(&format!("luau:{alias}"), &bytes))
                    .unwrap_or(false))
            })?,
        )?;
    }

    let config_api = lua.create_table()?;
    {
        let st = Arc::clone(&state);
        config_api.set(
            "set_wheel_fx",
            lua.create_function(
                move |_, (time_scale, blur, free_cursor): (Option<f32>, Option<bool>, Option<bool>)| {
                    if let Ok(mut fx) = st.wheel_fx.lock() {
                        fx.time_scale = time_scale.filter(|s| s.is_finite()).map(|s| s.clamp(0.1, 1.0));
                        fx.blur = blur;
                        fx.free_cursor = free_cursor.unwrap_or(false);
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    let actions = lua.create_table()?;
    for action in [
        "radio_toggle_song_favorite", "radio_play_song", "radio_playlist_create",
        "radio_playlist_rename", "radio_playlist_add", "radio_playlist_remove",
        "radio_playlist_move", "radio_playlist_play", "radio_playlist_stop",
        "radio_playlist_repeat", "radio_playlist_shuffle",
    ] {
        let st = Arc::clone(&state);
        actions.set(action, lua.create_function(move |_, args: mlua::Variadic<Value>| {
            if let Some(cmd) = library_command(action, &args) {
                st.push_action(LuauAction::RadioCommand(RadioCommand::Library(cmd)));
            }
            Ok(())
        })?)?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "toggle_tab",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::ToggleTab);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "activate_item",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::ActivateItem);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "select_wheel_slot",
            lua.create_function(move |_, idx_1based: usize| {
                if (1..=8).contains(&idx_1based) {
                    st.push_action(LuauAction::SelectWheelSlot(idx_1based));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "activate_wheel_slot",
            lua.create_function(move |_, idx_1based: usize| {
                if (1..=8).contains(&idx_1based) {
                    st.push_action(LuauAction::ActivateWheelSlot(idx_1based));
                }
                Ok(())
            })?,
        )?;
    }
    actions.set("cycle_wheel_slot", lua.create_function(|_, _: i32| Ok(false))?)?;
    actions.set("use_boost", lua.create_function(|_, ()| Ok(false))?)?;
    {
        let st = Arc::clone(&state);
        actions.set("vehicle_menu_tab", lua.create_function(move |_, index: u32| {
            st.push_action(LuauAction::VehicleMenu(MenuAction::Tab(index)));
            Ok(())
        })?)?;
        let st = Arc::clone(&state);
        actions.set("vehicle_menu_select", lua.create_function(move |_, (id, hash): (usize, Value)| {
            let hash = if hash.is_nil() { None } else {
                Some(radio_uint(hash).ok_or_else(|| mlua::Error::runtime("invalid station hash"))?)
            };
            st.push_action(LuauAction::VehicleMenu(MenuAction::Select(id, hash)));
            Ok(())
        })?)?;
        let st = Arc::clone(&state);
        actions.set("vehicle_menu_primary", lua.create_function(move |_, ()| {
            st.push_action(LuauAction::VehicleMenu(MenuAction::Primary));
            Ok(())
        })?)?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "use_health",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::UseHealth);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "tune_radio",
            lua.create_function(move |_, idx: usize| {
                st.push_action(LuauAction::TuneRadio(idx));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "radio_tune",
            lua.create_function(move |_, (hash, index): (Value, Value)| {
                let Some(hash) = radio_uint(hash).filter(|&h| h != 0) else { return Ok(()) };
                let index = if index.is_nil() {
                    None
                } else {
                    let Some(i) = radio_uint(index).and_then(|i| i32::try_from(i).ok()) else {
                        return Ok(());
                    };
                    Some(i)
                };
                st.push_action(LuauAction::RadioCommand(RadioCommand::TuneStation { index, hash }));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "radio_toggle_favorite",
            lua.create_function(move |_, hash: Value| {
                if let Some(hash) = radio_uint(hash).filter(|&h| h != 0) {
                    st.push_action(LuauAction::RadioToggleFavorite(hash));
                }
                Ok(())
            })?,
        )?;
    }
    for (name, max, make_command) in [
        ("radio_seek", f32::MAX, RadioCommand::SeekTrack as fn(f32) -> RadioCommand),
        ("radio_set_volume", 1.0, RadioCommand::SetVolume),
    ] {
        let st = Arc::clone(&state);
        actions.set(
            name,
            lua.create_function(move |_, value: f32| {
                if value.is_finite() {
                    st.push_action(LuauAction::RadioCommand(make_command(value.clamp(0.0, max))));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "vehicle_cmd",
            lua.create_function(move |_, mut args: mlua::MultiValue| {
                let Some(Value::String(name)) = args.pop_front() else {
                    return Err(mlua::Error::runtime("vehicle_cmd requires a command name"));
                };
                let arg = args.pop_front().map(|value| {
                    radio_uint(value).ok_or_else(|| mlua::Error::runtime("expected unsigned vehicle argument"))
                }).transpose()?;
                let command = VehicleCommand::parse(name.to_str()?.as_ref(), arg)
                    .filter(|_| args.is_empty())
                    .ok_or_else(|| mlua::Error::runtime("unknown vehicle command or invalid arguments"))?;
                st.push_action(LuauAction::VehicleCmd(command));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "pause_resume",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::PauseResume);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "pause_nav",
            lua.create_function(move |_, target: String| {
                st.push_action(LuauAction::PauseNav(target));
                Ok(())
            })?,
        )?;
    }
    // No script entry points for tab, carousel, episode or button gestures until
    // their owning stock controller callbacks are verified.
    for (name, confirm) in [("alert_confirm", true), ("alert_cancel", false)] {
        let st = Arc::clone(&state);
        actions.set(
            name,
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::AlertRespond(confirm));
                Ok(())
            })?,
        )?;
    }
    for (name, action) in [
        ("radio_toggle", LuauAction::RadioToggle),
        ("radio_pause_toggle", LuauAction::RadioCommand(RadioCommand::TogglePause)),
        ("radio_toggle_pause", LuauAction::RadioCommand(RadioCommand::TogglePause)),
        ("radio_prev_track", LuauAction::RadioCommand(RadioCommand::PrevTrack)),
        ("radio_next_track", LuauAction::RadioCommand(RadioCommand::SkipTrack)),
        ("radio_restart_track", LuauAction::RadioCommand(RadioCommand::RestartTrack)),
        ("radio_close", LuauAction::RadioClose),
        ("help_back", LuauAction::HelpBack),
        ("saveload_back", LuauAction::SaveLoadBack),
    ] {
        let st = Arc::clone(&state);
        actions.set(
            name,
            lua.create_function(move |_, ()| {
                st.push_action(action.clone());
                Ok(())
            })?,
        )?;
    }
    for (name, make_action, one_based) in [
        (
            "saveload_select",
            LuauAction::SaveLoadSelect as fn(u32) -> LuauAction,
            true,
        ),
        ("saveload_confirm", LuauAction::SaveLoadConfirm, false),
        ("saveload_delete", LuauAction::SaveLoadDelete, false),
        ("photo_select_tab", LuauAction::PhotoSelectTab, false),
        ("photo_activate_row", LuauAction::PhotoActivateRow, false),
        ("photo_select_row", LuauAction::PhotoSelectRow, false),
    ] {
        let st = Arc::clone(&state);
        actions.set(
            name,
            lua.create_function(move |_, value: f64| {
                if (0.0..=u32::MAX as f64).contains(&value)
                    && value.fract() == 0.0
                    && let Some(id) = (value as u32).checked_sub(u32::from(one_based))
                {
                    st.push_action(make_action(id));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "photo_set_frac",
            lua.create_function(move |_, (row, frac): (f64, f32)| {
                if (0.0..=u32::MAX as f64).contains(&row) && row.fract() == 0.0 && frac.is_finite() {
                    st.push_action(LuauAction::PhotoSetFrac { row: row as u32, frac: frac.clamp(0., 1.) });
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "photo_step",
            lua.create_function(move |_, (row, delta): (f64, i32)| {
                if (0.0..=u32::MAX as f64).contains(&row) && row.fract() == 0.0 && delta != 0 {
                    st.push_action(LuauAction::PhotoStep { row: row as u32, delta: delta.clamp(-1000, 1000) });
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "photo_action",
            lua.create_function(move |_, name: String| {
                st.push_action(LuauAction::PhotoAction(name));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "set_photo_capture_zone",
            lua.create_function(move |_, (x, y, w, h): (f32, f32, f32, f32)| {
                let bounds = [x, y, w, h];
                if bounds.iter().all(|v| v.is_finite()) && w > 0.0 && h > 0.0
                    && let Ok(mut zone) = st.photo_capture_zone.lock()
                {
                    *zone = Some(bounds);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "help_select",
            lua.create_function(move |_, (cat, ord): (f64, f64)| {
                let index = |v: f64| (0.0..=i32::MAX as f64).contains(&v) && v.fract() == 0.0;
                if index(cat) && index(ord) {
                    st.push_action(LuauAction::HelpSelect(cat as u32, ord as u32));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "pause_row",
            lua.create_function(move |_, idx_1based: usize| {
                if let Some(idx) = idx_1based.checked_sub(1) {
                    st.push_action(LuauAction::PauseRowIndex(idx));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "open_editor",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::OpenEditor);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "toggle_vehicle",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::ToggleVehicle);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "toggle_radio",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::ToggleRadio);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "toggle_weapons",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::ToggleWeapons);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "toggle_replace_esc",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::ToggleReplaceEsc);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "toggle_custom_settings",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::ToggleCustomSettings);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "toggle_replace_wheel",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::ToggleReplaceWheel);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "cycle_modular_hud",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::CycleModularHud);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "select_pack",
            lua.create_function(move |_, id: String| {
                st.push_action(LuauAction::SelectPack(id));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "next_pack",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::NextPack);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "settings_select_tab",
            lua.create_function(move |_, idx_1based: usize| {
                if let Some(idx) = idx_1based.checked_sub(1) {
                    st.push_action(LuauAction::SettingsSelectTab(idx));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "settings_back",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::SettingsBack);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "settings_toggle_stock",
            lua.create_function(move |_, ()| {
                st.push_action(LuauAction::SettingsToggleStock);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        let restore = lua.create_function(move |_, id: Option<usize>| {
            let intended = match id {
                Some(id) => {
                    let Some((ptr, _, _)) = st.resolve_setting_ptr(id) else { return Ok(()); };
                    Some(ptr)
                }
                None => None,
            };
            st.push_action(LuauAction::SettingsRestoreFocused(intended));
            Ok(())
        })?;
        actions.set("settings_restore_focused", restore.clone())?;
        // Legacy packs without an item handle can only request the actual native focus.
        actions.set("settings_restore_defaults", restore)?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "settings_set_bool",
            lua.create_function(move |_, (id, value): (usize, bool)| {
                if let Some((ptr, _, _)) = st.resolve_setting_ptr(id) {
                    st.push_action(LuauAction::SettingsMutation(SettingsMutation::SetBool {
                        ptr,
                        value,
                    }));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "settings_set_float",
            lua.create_function(move |_, (id, value): (usize, f32)| {
                if let Some((ptr, _, _)) = st.resolve_setting_ptr(id) {
                    st.push_action(LuauAction::SettingsMutation(SettingsMutation::SetFloat {
                        ptr,
                        value,
                    }));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "settings_set_int",
            lua.create_function(move |_, (id, value): (usize, i32)| {
                if let Some((ptr, is_64bit, is_u8)) = st.resolve_setting_ptr(id) {
                    let m = if is_u8 {
                        SettingsMutation::SetU8 {
                            ptr,
                            value: value.clamp(0, u8::MAX as i32) as u8,
                        }
                    } else if is_64bit {
                        SettingsMutation::SetInt64 {
                            ptr,
                            value: i64::from(value),
                        }
                    } else {
                        SettingsMutation::SetInt { ptr, value }
                    };
                    st.push_action(LuauAction::SettingsMutation(m));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "settings_set_enum",
            lua.create_function(move |_, (id, idx): (usize, i32)| {
                if let Some((ptr, _, _)) = st.resolve_setting_ptr(id) {
                    st.push_action(LuauAction::SettingsMutation(
                        SettingsMutation::SetHashEnumIndex { ptr, idx },
                    ));
                }
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        actions.set(
            "settings_trigger",
            lua.create_function(move |_, id: usize| {
                if let Some((ptr, _, _, action_hash, pengvin)) = st.setting_handle(id) {
                    let mutation = if pengvin && action_hash != 0 {
                        SettingsMutation::TriggerPengvinAction { action_hash }
                    } else {
                        SettingsMutation::TriggerAction { ptr }
                    };
                    st.push_action(LuauAction::SettingsMutation(mutation));
                }
                Ok(())
            })?,
        )?;
    }

    viui.set("assets", assets)?;
    viui.set("draw", draw)?;
    viui.set("fonts", fonts_api)?;
    viui.set("config", config_api)?;
    viui.set("actions", actions)?;
    viui.set("version", env!("CARGO_PKG_VERSION"))?;
    lua.globals().set("viui", viui)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_textured_quad(
    ov: &Overlay,
    canvas_id: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    c: [f32; 4],
) {
    let verts = [
        MeshVertex { x, y, u: u0, v: v0, r: c[0], g: c[1], b: c[2], a: c[3] },
        MeshVertex { x: x + w, y, u: u1, v: v0, r: c[0], g: c[1], b: c[2], a: c[3] },
        MeshVertex { x: x + w, y: y + h, u: u1, v: v1, r: c[0], g: c[1], b: c[2], a: c[3] },
        MeshVertex { x, y: y + h, u: u0, v: v1, r: c[0], g: c[1], b: c[2], a: c[3] },
    ];
    ov.draw_mesh(canvas_id, &verts, &[0, 1, 2, 0, 2, 3]);
}

#[allow(clippy::too_many_arguments)]
fn build_ctx_table(
    lua: &Lua,
    screen_w: f32,
    screen_h: f32,
    timing: FrameTiming,
    pointer: PointerFrame,
    left_pressed: bool,
    theme: &ResolvedTheme,
    qs: Option<&QuickSelectSnapshot>,
    prompts: Option<&PromptsBarSnapshot>,
    hud: Option<&HudTelemetrySnapshot>,
    hud_mode: Option<&str>,
    radio: Option<&RadioSnapshot>,
    vehicle: Option<&VehicleSnapshot>,
    widgets: &FrameWidgets,
) -> mlua::Result<Table> {
    let ctx = lua.create_table()?;

    let screen_t = lua.create_table()?;
    screen_t.set("width", screen_w)?;
    screen_t.set("height", screen_h)?;
    ctx.set("surface", screen_t.clone())?;
    ctx.set("screen", screen_t)?;

    let time_t = lua.create_table()?;
    time_t.set("dt", timing.dt)?;
    time_t.set("elapsed", timing.elapsed)?;
    time_t.set("frame", timing.frame)?;
    ctx.set("time", time_t)?;

    if let Some(hud) = hud {
        let player_t = lua.create_table()?;
        player_t.set("on_screen", hud.player_on_screen)?;
        player_t.set("screen_x", hud.player_screen_x)?;
        player_t.set("screen_y", hud.player_screen_y)?;
        ctx.set("player", player_t)?;
    }

    let ptr_t = lua.create_table()?;
    ptr_t.set("x", pointer.x)?;
    ptr_t.set("y", pointer.y)?;
    ptr_t.set("dx", pointer.dx)?;
    ptr_t.set("dy", pointer.dy)?;
    ptr_t.set("left_released", pointer.left_released)?;
    ptr_t.set("left_down", pointer.left_down)?;
    ptr_t.set("right_pressed", pointer.right_pressed)?;
    ptr_t.set("left_pressed", left_pressed || pointer.left_pressed)?;
    ptr_t.set("wheel", pointer.wheel)?;
    ctx.set("pointer", ptr_t)?;
    ctx.set("keys", widgets.keys.table(lua)?)?;

    let theme_t = lua.create_table()?;
    theme_t.set("accent", color_to_lua(lua, theme.accent)?)?;
    theme_t.set("accent_soft", color_to_lua(lua, theme.accent_soft)?)?;
    theme_t.set("surface_bg", color_to_lua(lua, theme.surface_bg)?)?;
    theme_t.set("surface_alt", color_to_lua(lua, theme.surface_alt)?)?;
    theme_t.set("surface_border", color_to_lua(lua, theme.surface_border)?)?;
    theme_t.set("text_primary", color_to_lua(lua, theme.text_primary)?)?;
    theme_t.set("text_muted", color_to_lua(lua, theme.text_muted)?)?;
    theme_t.set("danger", color_to_lua(lua, theme.danger)?)?;
    theme_t.set("success", color_to_lua(lua, theme.success)?)?;
    theme_t.set("corner_radius", theme.corner_radius)?;
    let cfg = theme.minimap_frame;
    let frame = lua.create_table()?;
    frame.set("style", cfg.style.key())?;
    frame.set("enabled", cfg.style.is_enabled())?;
    frame.set("thickness", cfg.thickness)?;
    frame.set("corner_radius", cfg.corner_radius)?;
    frame.set("padding", cfg.padding)?;
    frame.set("corner_length", cfg.corner_length)?;
    frame.set("glow_strength", cfg.glow_strength)?;
    frame.set("inner_vignette", cfg.inner_vignette)?;
    frame.set("accent_ticks", cfg.accent_ticks)?;
    frame.set("border_color", color_to_lua(lua, cfg.border_color)?)?;
    frame.set("accent_color", color_to_lua(lua, cfg.accent_color)?)?;
    theme_t.set("minimap_frame", frame)?;
    ctx.set("theme", theme_t)?;

    if let Some(qs) = qs {
        let wt = lua.create_table()?;
        wt.set("open", qs.open)?;
        wt.set(
            "tab",
            match qs.tab {
                QuickSelectTab::Weapons => "weapons",
                QuickSelectTab::Items => "items",
            },
        )?;
        if let Some(s) = qs.selected_slot {
            wt.set("selected_slot", s + 1)?; // 1-based for Luau
        }
        wt.set("center_title", qs.center_title.as_str())?;
        wt.set("center_subtitle", qs.center_subtitle.as_str())?;

        let slots_t = lua.create_table()?;
        for (i, slot) in qs.slots.iter().enumerate() {
            let st = lua.create_table()?;
            st.set("occupied", slot.occupied)?;
            st.set("has_badge", slot.has_badge)?;
            st.set("sublabel", slot.sublabel.as_str())?;
            st.set("count_text", slot.count_text.as_str())?;
            st.set("cycle_index", slot.cycle_index)?;
            st.set("cycle_total", slot.cycle_total)?;
            st.set("item_name", slot.item_name.as_str())?;
            st.set("icon_kind", slot.icon_kind.as_str())?;
            slots_t.raw_set(i + 1, st)?;
        }
        wt.set("slots", slots_t)?;

        let med_t = lua.create_table()?;
        for (i, med) in qs.medicine.iter().enumerate() {
            let mt = lua.create_table()?;
            mt.set("present", med.present)?;
            mt.set("qty", med.qty_text.as_str())?;
            med_t.raw_set(i + 1, mt)?;
        }
        wt.set("medicine", med_t)?;

        let p_t = lua.create_table()?;
        for (i, p) in qs.prompts.iter().enumerate() {
            p_t.raw_set(i + 1, p.as_str())?;
        }
        wt.set("prompts", p_t)?;
        ctx.set("wheel", wt)?;
    }

    if let Some(prompts) = prompts {
        let pt = lua.create_table()?;
        for (i, entry) in prompts.entries.iter().enumerate() {
            let et = lua.create_table()?;
            et.set("label", entry.label.as_str())?;
            let kt = lua.create_table()?;
            for (k_i, k) in entry.keys.iter().enumerate() {
                kt.raw_set(k_i + 1, k.as_str())?;
            }
            et.set("keys", kt)?;
            et.set("node_id", entry.node_id.map(|id| format!("{id:#018x}")))?;
            et.set("action_hashes", lua.create_sequence_from(entry.action_hashes.iter().copied())?)?;
            pt.raw_set(i + 1, et)?;
        }
        ctx.set("prompts", pt)?;
    }

    if let Some(hud) = hud {
        let ht = lua.create_table()?;
        if let Some(mode) = hud_mode {
            ht.set("mode", mode)?;
        }
        ht.set("ready", hud.ready)?;
        ht.set("gameplay_active", hud.gameplay_active)?;
        ht.set("health", hud.health)?;
        ht.set("max_health", hud.max_health)?;
        ht.set("armor", hud.armor)?;
        ht.set("stamina", hud.stamina)?;
        ht.set("max_stamina", hud.max_stamina)?;
        ht.set("focus", hud.focus_meter)?;
        ht.set("focus_active", hud.focus_active)?;
        ht.set("cash", hud.cash)?;
        ht.set("bank", hud.bank)?;
        ht.set("active_weapon", hud.active_weapon_name.as_str())?;
        ht.set("weapon_icon", crate::classify_weapon_icon(&hud.active_weapon_name, 0))?;
        // Keep the original capacity field compatible with installed scripts.
        ht.set("ammo_clip", hud.active_max_clip)?;
        ht.set("ammo_loaded", hud.active_loaded_rounds)?;
        ht.set("ammo_total", hud.active_ammo_total)?;
        ht.set("wanted_level", hud.wanted_level)?;
        ht.set("wanted_evading", hud.wanted_evading)?;
        ht.set("show_health", hud.show_health_dynamic)?;
        ht.set("show_armor", hud.show_armor_dynamic)?;
        ht.set("show_focus", hud.show_focus_dynamic)?;
        ht.set("show_vitals", hud.show_vitals_dynamic)?;
        ht.set("show_money", hud.show_money_dynamic)?;
        ht.set("show_weapon", hud.show_weapon_dynamic)?;
        ht.set("show_stamina", hud.show_stamina_bar)?;
        ctx.set("hud", ht)?;
    }

    let layout = lua.create_table()?;
    for elem in &widgets.layout.elements {
        if !elem.is_hud_widget() && !matches!(elem.id.as_str(), "minimap" | "radio_panel") {
            continue;
        }
        let [x, y, w, h] = elem.screen_rect_px(screen_w.max(640.0), screen_h.max(360.0));
        let rect = lua.create_table_with_capacity(0, 7)?;
        rect.set("x", x)?;
        rect.set("y", y)?;
        rect.set("w", w)?;
        rect.set("h", h)?;
        rect.set("scale", elem.scale)?;
        rect.set("visible", elem.visible)?;
        rect.set("background", elem.effective_background(theme.hud_widget_backgrounds))?;
        rect.set_readonly(true);
        layout.set(elem.id.as_str(), rect)?;
    }
    layout.set_readonly(true);
    ctx.set("layout", &layout)?;

    if let Some(radio) = radio {
        let rt = lua.create_table()?;
        let spectrum = lua.create_sequence_from(radio.spectrum)?;
        spectrum.set_readonly(true);
        rt.set("spectrum", spectrum)?;
        rt.set("open", widgets.radio_open)?;
        rt.set("session", widgets.radio_session)?;
        rt.set("has_radio", radio.has_radio)?;
        rt.set("rect", layout.get::<Table>("radio_panel")?)?;
        rt.set("active_name", radio.active_station_name())?;
        rt.set("track_sound_hash", radio.track_sound_hash)?;
        rt.set("radio_on", radio.radio_on)?;
        rt.set("active_index", radio.active_index)?;
        rt.set("active_hash", radio.active_hash)?;
        rt.set("playing_hash", radio.playing_hash)?;
        rt.set("tuned_hash", radio.tuned_hash)?;
        rt.set("active_hex", format!("{:08x}", radio.active_hash))?;
        rt.set("active_slug", station_slug(radio.active_station_name()))?;
        let stations = lua.create_table_with_capacity(radio.stations.len(), 0)?;
        for (i, station) in radio.stations.iter().enumerate() {
            let row = lua.create_table_with_capacity(0, 7)?;
            row.set("index", station.index)?;
            row.set("hash", station.hash)?;
            row.set("hex", format!("{:08x}", station.hash))?;
            row.set("slug", station_slug(&station.name))?;
            row.set("name", station.name.as_str())?;
            row.set("active", radio.is_active_station(station))?;
            row.set("favorite", widgets.favorites.contains(&station.hash))?;
            row.set_readonly(true);
            stations.raw_set(i + 1, row)?;
        }
        stations.set_readonly(true);
        rt.set("stations", stations)?;
        let favorites = lua.create_table()?;
        for (i, station) in radio.favorite_stations(&widgets.favorites).enumerate() {
            let row = lua.create_table_with_capacity(0, 3)?;
            row.set("hash", station.hash)?;
            row.set("name", station.name.as_str())?;
            row.set("active", radio.is_active_station(station))?;
            row.set_readonly(true);
            favorites.raw_set(i + 1, row)?;
        }
        favorites.set_readonly(true);
        rt.set("favorites", favorites)?;
        set_radio_library(lua, &rt, radio)?;
        rt.set("now_playing", radio.now_playing.as_str())?;
        rt.set("track_time_s", radio.track_time_s)?;
        rt.set("track_duration_s", radio.track_duration_s)?;
        rt.set("volume", if radio.volume.is_finite() { radio.volume.clamp(0.0, 1.0) } else { 0.0 })?;
        rt.set("paused", radio.paused)?;
        rt.set("station_count", radio.stations.len())?;
        rt.set_readonly(true);
        ctx.set("radio", rt)?;
    }

    if let Some(veh) = vehicle {
        let vt = lua.create_table()?;
        vt.set("in_vehicle", veh.in_vehicle)?;
        vt.set("name", veh.name.as_str())?;
        vt.set("engine_on", veh.engine_running)?;
        vt.set("headlights", veh.headlight_state)?;
        vt.set("hazards", veh.hazards_on)?;
        vt.set("locked", veh.doors_locked)?;
        vt.set("doors_open", veh.door_open.iter().any(|&open| open))?;
        vt.set("roof_open", matches!(veh.roof_state, 1 | 2))?;
        vt.set("indicators_left", veh.left_blinker_on)?;
        vt.set("indicators_right", veh.right_blinker_on)?;
        vt.set("engine_running", veh.engine_running)?;
        vt.set("headlight_state", veh.headlight_state)?;
        vt.set("hazards_on", veh.hazards_on)?;
        vt.set("doors_locked", veh.doors_locked)?;
        vt.set("is_convertible", veh.is_convertible)?;
        ctx.set("vehicle", vt)?;
    }

    Ok(ctx)
}

fn attach_vehicle_menu(
    lua: &Lua,
    ctx: &Table,
    menu: &VehicleMenuSnapshot,
    radio: &RadioSnapshot,
    sw: f32,
    sh: f32,
    state: &ScopedDrawState,
) -> mlua::Result<()> {
    let rect = |r: Rect| -> mlua::Result<Table> {
        let t = lua.create_table()?;
        t.set("x", r.x)?;
        t.set("y", r.y)?;
        t.set("w", r.w)?;
        t.set("h", r.h)?;
        Ok(t)
    };
    let m = lua.create_table()?;
    m.set("open", true)?;
    m.set("spectrum", ctx.get::<Table>("radio")?.get::<Table>("spectrum")?)?;
    m.set("page_hash", menu.page_hash)?;
    m.set("tab", menu.tab.name())?;
    m.set("title", menu.title.as_str())?;
    m.set("detail", menu.detail.as_str())?;
    m.set("artist", menu.artist.as_deref())?;
    m.set("elapsed", menu.elapsed.as_deref())?;
    m.set("duration", menu.duration.as_deref())?;
    m.set("progress", menu.progress())?;
    m.set("primary_action", menu.primary_action.as_str())?;
    m.set("secondary_action", menu.secondary_action.as_deref())?;
    m.set("centered_cell", menu.centered_cell)?;
    let carousel_hash = menu.carousel_station(radio);
    m.set("carousel_hash", carousel_hash)?;
    m.set("playing_hash", radio.playing_hash)?;
    m.set("tuned_hash", radio.tuned_hash)?;
    m.set("playing_position", station_position(radio, radio.playing_hash).map(|i| i + 1))?;
    m.set("tuned_position", station_position(radio, radio.tuned_hash).map(|i| i + 1))?;
    let v = menu.screen(menu.viewport, sw, sh);
    let viewport = rect(v)?;
    viewport.set_readonly(true);
    m.set("viewport", viewport)?;
    let mut handles = CarouselHandles { cells: Vec::new(), station: None };
    let cells = lua.create_table_with_capacity(menu.cells.len(), 0)?;
    for c in &menu.cells {
        let r = menu.screen(c.effective_rect, sw, sh);
        let row = rect(r)?;
        row.set("id", c.id)?;
        row.set("visible", c.intersects_viewport)?;
        row.set("centered", c.centered)?;
        row.set("has_tex", c.texture_key != 0)?;
        row.set_readonly(true);
        cells.raw_set(c.id, row)?;
        if let Some(anchor) = menu.anchor(c, NativeArtwork::CarouselIcon, 1.) {
            handles.cells.push((c.id, r, anchor));
            if c.centered && v.contains(r.x, r.y) && v.contains(r.x + r.w, r.y + r.h) {
                handles.station = carousel_hash.map(|hash| (c.id, hash));
            }
        }
    }
    cells.set_readonly(true);
    m.set("cells", cells)?;
    let episodes = lua.create_table_with_capacity(menu.episodes.len(), 0)?;
    for (i, e) in menu.episodes.iter().enumerate() {
        let row = lua.create_table()?;
        row.set("label", e.label.as_str())?;
        row.set("active", e.active)?;
        row.set_readonly(true);
        episodes.raw_set(i + 1, row)?;
    }
    episodes.set_readonly(true);
    m.set("episodes", episodes)?;
    if let Some(meta) = &menu.vehicle {
        let t = lua.create_table()?;
        t.set("make", meta.make.as_str())?;
        t.set("model", meta.model.as_str())?;
        t.set("access_label", meta.access_label.as_str())?;
        t.set("access_value", meta.access_value.as_str())?;
        t.set("sell_label", meta.sell_label.as_str())?;
        t.set("sell_value", meta.sell_value.as_str())?;
        t.set_readonly(true);
        m.set("metadata", t)?;
    }
    m.set_readonly(true);
    ctx.set("vehicle_menu", m)?;
    *state.carousel.lock().map_err(|_| mlua::Error::runtime("carousel unavailable"))? = Some(handles);
    Ok(())
}

fn attach_minimap_table(lua: &Lua, ctx: &Table, view: MinimapViewContext) -> mlua::Result<()> {
    let MinimapViewContext {
        rect,
        active,
        expanded,
    } = view;
    let map = lua.create_table()?;
    map.set("x", rect.x)?;
    map.set("y", rect.y)?;
    map.set("w", rect.w)?;
    map.set("h", rect.h)?;
    map.set("active", active)?;
    map.set("expanded", expanded)?;
    ctx.set("minimap", map)
}

fn attach_pause_table(lua: &Lua, ctx: &Table, p: &PauseViewContext<'_>) -> mlua::Result<()> {
    // Existing root scripts can still annotate their local tables.
    let readonly = p.page == "game";
    let pt = lua.create_table()?;
    pt.set("page", p.page)?;
    pt.set("replace_stock", p.replace_stock)?;
    pt.set("custom_settings", p.custom_settings)?;
    pt.set("replace_wheel", p.replace_wheel)?;
    pt.set("hud_mode", p.hud_mode)?;
    pt.set("hud_active", p.hud_active)?;
    pt.set("active_pack_id", p.active_pack_id)?;
    pt.set("active_pack_name", p.active_pack_name)?;

    let packs_t = lua.create_table()?;
    for (i, (id, name, has_script)) in p.packs.iter().enumerate() {
        let t = lua.create_table()?;
        t.set("id", id.as_str())?;
        t.set("name", name.as_str())?;
        t.set("has_script", *has_script)?;
        t.set_readonly(readonly);
        packs_t.raw_set(i + 1, t)?;
    }
    packs_t.set_readonly(readonly);
    pt.set("packs", packs_t)?;

    let rows_t = lua.create_table()?;
    let mission_rows = lua.create_table()?;
    for (i, row) in p.live_rows.iter().enumerate() {
        if row.is_mission && row.actionable() && !row.label.trim().is_empty() {
            let mission = lua.create_table()?;
            mission.set("index", i + 1)?;
            mission.set("label", row.label.as_str())?;
            mission.set("is_danger", row.is_danger)?;
            // Luau numbers cannot represent all 64-bit grid IDs exactly.
            mission.set("grid_id", format!("{:#018x}", row.grid_id))?;
            mission.set_readonly(readonly);
            mission_rows.push(mission)?;
        }
        let t = lua.create_table()?;
        t.set("index", i + 1)?;
        t.set("label", row.label.as_str())?;
        t.set("kind", row.kind.as_str())?;
        t.set("action", row.game_action)?;
        t.set("enabled", row.enabled_153)?;
        t.set("provider_available", row.provider_available)?;
        t.set("actionable", row.actionable())?;
        t.set("is_mission", row.is_mission)?;
        t.set("is_danger", row.is_danger)?;
        t.set_readonly(readonly);
        rows_t.raw_set(i + 1, t)?;
    }
    rows_t.set_readonly(readonly);
    pt.set("rows", rows_t)?;
    mission_rows.set_readonly(readonly);
    pt.set("mission_rows", mission_rows)?;

    let empty = PauseActivitySnapshot::default();
    let snapshot = p.activity.unwrap_or(&empty);
    let activity = lua.create_table()?;
    activity.set("active", snapshot.is_active())?;
    activity.set("chapter", snapshot.chapter.as_str())?;
    activity.set("title", snapshot.title.as_str())?;
    let actions = lua.create_table()?;
    for row in &snapshot.actions {
        let action = lua.create_table()?;
        action.set("id", format!("{:#018x}", row.id))?;
        action.set("label", row.label.as_str())?;
        action.set("actionable", row.actionable())?;
        action.set("is_danger", row.is_danger)?;
        action.set("channel", row.accept_script_channel)?;
        action.set("msg", row.accept_script_msg)?;
        let index = p.live_rows.iter().position(|live| live.grid_id == row.grid_id && live.id == row.id);
        action.set("index", index.map(|i| i + 1))?;
        action.set_readonly(readonly);
        actions.push(action)?;
    }
    actions.set_readonly(readonly);
    activity.set("actions", actions)?;
    activity.set_readonly(readonly);
    pt.set("activity", activity)?;

    let game_avail = lua.create_table()?;
    game_avail.set("save", p.game_available[0])?;
    game_avail.set("load", p.game_available[1])?;
    game_avail.set("new", p.game_available[2])?;
    game_avail.set_readonly(readonly);
    pt.set("game_available", game_avail)?;
    pt.set_readonly(readonly);

    ctx.set("pause", pt)?;
    Ok(())
}

fn attach_saveload_table(lua: &Lua, ctx: &Table, snap: SaveLoadSnapshot) -> mlua::Result<()> {
    let page = lua.create_table()?;
    page.set("active", snap.active)?;
    page.set("vm_attached", snap.vm_attached)?;
    page.set("ready", snap.ready)?;
    page.set("mode", snap.mode)?;
    page.set("selected_index", snap.selected_index)?;
    page.set("slot_count", snap.slot_count)?;
    let slots = lua.create_table_with_capacity(snap.slots.len(), 0)?;
    for slot in snap.slots {
        let item = lua.create_table()?;
        item.set("index", slot.index)?;
        item.set("physical_slot", slot.physical_slot)?;
        item.set("title", slot.title)?;
        item.set("date", slot.date)?;
        item.set("time", slot.time)?;
        item.set("mission_title", slot.mission_title)?;
        item.set("description", slot.description)?;
        item.set("action", slot.action)?;
        item.set("is_autosave", slot.is_autosave)?;
        item.set("is_damaged", slot.is_damaged)?;
        item.set("can_delete", slot.can_delete)?;
        item.set("can_action", slot.can_action)?;
        item.set_readonly(true);
        slots.raw_set(slot.index, item)?;
    }
    slots.set_readonly(true);
    page.set("slots", slots)?;
    page.set_readonly(true);
    ctx.set("saveload", page)
}

fn attach_alert_table(lua: &Lua, ctx: &Table, snap: &AlertModalSnapshot) -> mlua::Result<()> {
    let alert = lua.create_table()?;
    alert.set("active", snap.active)?;
    alert.set("title", snap.title.as_str())?;
    alert.set("body", snap.body.as_str())?;
    alert.set("confirm_label", snap.confirm_label.as_str())?;
    alert.set("cancel_label", snap.cancel_label.as_str())?;
    alert.set("has_cancel", snap.has_cancel)?;
    alert.set("hold_mask", snap.hold_mask)?;
    let hashes = lua.create_sequence_from(snap.button_hashes)?;
    hashes.set_readonly(true);
    alert.set("button_hashes", hashes)?;
    alert.set_readonly(true);
    ctx.set("alert", alert)
}

fn attach_help_table(lua: &Lua, ctx: &Table, snap: HelpSnapshot) -> mlua::Result<()> {
    let help = lua.create_table()?;
    help.set("active", snap.active)?;
    help.set("app_hash", snap.app_hash)?;
    help.set("page_id", format!("{:#018x}", snap.page_id))?;
    help.set("vm_attached", snap.vm_attached)?;
    help.set("source_count", snap.source_count)?;
    help.set("primary_count", snap.primary_count)?;
    help.set("detail_count", snap.detail_count)?;
    help.set("effective_detail_count", snap.effective_detail_count)?;
    help.set("entry_count", snap.entry_count)?;
    help.set("primary_index", snap.primary_index)?;
    help.set("secondary_index", snap.secondary_index)?;
    help.set("derived_index", snap.derived_index)?;
    help.set("title_hash", snap.title_hash)?;
    help.set("title", snap.title)?;
    help.set("description_hash", snap.description_hash)?;
    let runs = lua.create_table()?;
    let markup_source = if !snap.raw_description.is_empty() {
        snap.raw_description.as_str()
    } else {
        snap.description.as_str()
    };
    for paragraph in crate::help_markup::parse_help_markup(markup_source) {
        let line = lua.create_table()?;
        for run in paragraph {
            use crate::help_markup::HelpRun;
            let entry = lua.create_table()?;
            match run {
                HelpRun::Text(text) => {
                    entry.set("kind", "text")?;
                    entry.set("text", text)?;
                }
                HelpRun::Keycap(text) => {
                    entry.set("kind", "keycap")?;
                    entry.set("label", text.as_str())?;
                    entry.set("text", text)?;
                }
                HelpRun::Icon { raw_tag, icon_id, label } => {
                    entry.set("kind", "icon")?;
                    entry.set("icon_id", icon_id)?;
                    entry.set("raw_tag", raw_tag)?;
                    entry.set("text", label.as_str())?;
                    entry.set("label", label)?;
                }
            }
            entry.set_readonly(true);
            line.raw_push(entry)?;
        }
        line.set_readonly(true);
        runs.raw_push(line)?;
    }
    runs.set_readonly(true);
    help.set("runs", runs)?;
    help.set("description", snap.description)?;
    let categories = lua.create_table_with_capacity(snap.categories.len(), 0)?;
    for (i, category) in snap.categories.into_iter().enumerate() {
        let item = lua.create_table()?;
        item.set("source_index", category.source_index)?;
        item.set("active", category.source_index as i32 == snap.primary_index)?;
        item.set("id", category.id)?;
        item.set("label_hash", category.label_hash)?;
        item.set("label", category.label)?;
        item.set_readonly(true);
        categories.raw_set(i + 1, item)?;
    }
    categories.set_readonly(true);
    help.set("categories", categories)?;
    let sections = lua.create_table_with_capacity(snap.sections.len(), 0)?;
    let articles = lua.create_table()?;
    for (i, section) in snap.sections.into_iter().enumerate() {
        let group = lua.create_table()?;
        group.set("id", section.id)?;
        group.set("label_hash", section.label_hash)?;
        group.set("label", section.label.as_str())?;
        let rows = lua.create_table_with_capacity(section.articles.len(), 0)?;
        for (j, article) in section.articles.into_iter().enumerate() {
            let item = lua.create_table()?;
            item.set("id", article.id)?;
            item.set("ordinal", article.ordinal)?;
            item.set("label_hash", article.label_hash)?;
            item.set("label", article.label)?;
            item.set("section_label", section.label.as_str())?;
            item.set("active", article.ordinal as i32 == snap.secondary_index)?;
            item.set_readonly(true);
            articles.raw_set(article.ordinal as usize + 1, &item)?;
            rows.raw_set(j + 1, item)?;
        }
        rows.set_readonly(true);
        group.set("articles", rows)?;
        group.set_readonly(true);
        sections.raw_set(i + 1, group)?;
    }
    sections.set_readonly(true);
    articles.set_readonly(true);
    help.set("sections", sections)?;
    help.set("articles", articles)?;
    help.set_readonly(true);
    ctx.set("help", help)
}

fn attach_photo_table(lua: &Lua, ctx: &Table, snap: PhotoTelemetrySnapshot) -> mlua::Result<()> {
    let photo = lua.create_table()?;
    photo.set("active", snap.active)?;
    photo.set("clock", snap.clock)?;
    photo.set("last_active_stamp", snap.last_active_stamp)?;
    photo.set("activity_delta", snap.activity_delta)?;
    photo.set("take_status_fallback", snap.take_status_fallback)?;
    if let Some(f) = snap.filter {
        let filter = lua.create_table()?;
        filter.set("transitioning", f.transitioning)?;
        filter.set("progress", f.progress)?;
        filter.set("duration_ms", f.duration_ms)?;
        filter.set("f00", f.f00)?;
        filter.set("f04", f.f04)?;
        filter.set("f08", f.f08)?;
        filter.set("f0c", f.f0c)?;
        filter.set("f10", f.f10)?;
        filter.set("f14", f.f14)?;
        filter.set("f18", f.f18)?;
        filter.set("f1c", f.f1c)?;
        filter.set_readonly(true);
        photo.set("filter", filter)?;
    }
    photo.set("ui_hidden", snap.ui_hidden)?;
    photo.set("active_tab", snap.active_tab)?;
    photo.set("tab_count", snap.tab_count)?;
    photo.set("tab_title", snap.tab_title)?;
    photo.set("description", snap.description)?;
    photo.set("toast_visible", snap.toast_visible)?;
    photo.set("toast_text", snap.toast_text)?;
    photo.set("selected_row", u32::try_from(snap.selected_row).ok())?;
    let rows = lua.create_table_with_capacity(snap.rows.len(), 0)?;
    for (i, row) in snap.rows.into_iter().enumerate() {
        let entry = lua.create_table()?;
        entry.set("index", row.index)?;
        entry.set("label", row.label)?;
        entry.set("value", row.value)?;
        entry.set("kind", row.kind)?;
        entry.set("selected", row.selected)?;
        entry.set("disabled", row.disabled)?;
        entry.set("toggle_on", row.toggle_on)?;
        entry.set("enum_index", row.enum_index)?;
        entry.set("enum_count", row.enum_count)?;
        entry.set("has_meter", row.has_meter)?;
        entry.set("meter_min", row.meter_min)?;
        entry.set("meter_max", row.meter_max)?;
        entry.set("meter_start", row.meter_start)?;
        entry.set("meter_value", row.meter_value)?;
        entry.set("meter_target", row.meter_target)?;
        entry.set("meter_frac", row.meter_frac)?;
        entry.set("meter_start_frac", row.meter_start_frac)?;
        entry.set_readonly(true);
        rows.raw_set(i + 1, entry)?;
    }
    rows.set_readonly(true);
    photo.set("rows", rows)?;
    let prompts = lua.create_table_with_capacity(snap.prompts.len(), 0)?;
    for (i, prompt) in snap.prompts.into_iter().enumerate() {
        let entry = lua.create_table()?;
        entry.set("label", prompt.label)?;
        entry.set("key", prompt.key)?;
        entry.set("node_id", prompt.node_id.map(|id| format!("{id:#018x}")))?;
        let hashes = lua.create_sequence_from(prompt.action_hashes)?;
        hashes.set_readonly(true);
        entry.set("action_hashes", hashes)?;
        entry.set_readonly(true);
        prompts.raw_set(i + 1, entry)?;
    }
    prompts.set_readonly(true);
    photo.set("prompts", prompts)?;
    photo.set_readonly(true);
    ctx.set("photo", photo)
}

fn attach_settings_table(
    lua: &Lua,
    ctx: &Table,
    snap: &SettingsSnapshot,
    state: &ScopedDrawState,
) -> mlua::Result<()> {
    let st = lua.create_table()?;
    st.set("active_tab", snap.active_tab + 1)?;
    st.set("is_pengvin", snap.is_pengvin)?;
    st.set("total_items", snap.total_items())?;

    let tabs_t = lua.create_table()?;
    for (i, tab) in snap.tabs.iter().enumerate() {
        let t = lua.create_table()?;
        t.set("index", tab.index + 1)?;
        t.set("id", tab.id)?;
        t.set("title_key", tab.title_key)?;
        t.set("secondary_key", tab.secondary_key)?;
        t.set("layout_key", tab.layout_key)?;
        t.set("selected", tab.selected)?;
        t.set("label", tab.label.as_str())?;
        tabs_t.raw_set(i + 1, t)?;
    }
    st.set("tabs", tabs_t)?;

    let mut ptrs = state
        .settings_item_ptrs
        .lock()
        .map_err(|_| mlua::Error::RuntimeError("settings ptr lock poisoned".into()))?;
    ptrs.clear();

    let secs_t = lua.create_table()?;
    for (s_i, sec) in snap.sections.iter().enumerate() {
        let sec_t = lua.create_table()?;
        sec_t.set("title", sec.title.as_str())?;
        let items_t = lua.create_table()?;
        for (i_i, item) in sec.items.iter().enumerate() {
            let effective_disabled = item.disabled || (snap.is_pengvin && item.state != 0);
            let ptr = if effective_disabled { 0 } else { item.ptr };
            ptrs.push((ptr, item.is_64bit, item.is_u8, item.action_hash, snap.is_pengvin));
            let id_1based = ptrs.len();
            let it = lua.create_table()?;
            it.set("id", id_1based)?;
            it.set("title", item.title.as_str())?;
            it.set("desc", item.desc.as_str())?;
            it.set("disabled", effective_disabled)?;
            it.set("disabled_reason", item.disabled_reason.as_str())?;
            it.set("is_64bit", item.is_64bit)?;
            it.set("is_u8", item.is_u8)?;
            it.set("value_label", crate::custom_pengvin::value_label(item))?;
            if !item.options.is_empty() {
                let opts_t = lua.create_table()?;
                for (o_i, opt) in item.options.iter().enumerate() {
                    opts_t.raw_set(o_i + 1, opt.as_str())?;
                }
                it.set("options", opts_t)?;
            }
            if item.option_count > 1 {
                it.set("option_count", item.option_count)?;
                it.set("selected_option", item.selected_option + 1)?;
            }
            match &item.kind {
                SettingValueKind::Bool(v) => {
                    it.set("kind", "bool")?;
                    it.set("value_bool", *v)?;
                }
                SettingValueKind::Float { val, min, max, step } => {
                    it.set("kind", "float")?;
                    it.set("value_num", *val)?;
                    it.set("min", *min)?;
                    it.set("max", *max)?;
                    it.set("step", *step)?;
                }
                SettingValueKind::IntSlider { val, min, max, step } => {
                    it.set("kind", "int_slider")?;
                    it.set("value_num", *val)?;
                    it.set("min", *min)?;
                    it.set("max", *max)?;
                    it.set("step", *step)?;
                }
                SettingValueKind::Int { val, min, max, step } => {
                    it.set("kind", "int")?;
                    it.set("value_num", *val)?;
                    it.set("min", *min)?;
                    it.set("max", *max)?;
                    it.set("step", *step)?;
                }
                SettingValueKind::HashEnum { idx, max, .. } => {
                    it.set("kind", "enum")?;
                    it.set("enum_idx", *idx)?;
                    it.set("enum_max", *max)?;
                }
                SettingValueKind::Action => {
                    it.set("kind", "action")?;
                }
                SettingValueKind::Preview => {
                    it.set("kind", "preview")?;
                }
                SettingValueKind::Unknown(_) => {
                    it.set("kind", "unknown")?;
                }
            }
            items_t.raw_set(i_i + 1, it)?;
        }
        sec_t.set("items", items_t)?;
        secs_t.raw_set(s_i + 1, sec_t)?;
    }
    st.set("sections", secs_t)?;
    ctx.set("settings", st)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fwui_hooks::{HelpCategorySnapshot, PauseRowKind, PhotoFilterSnapshot};

    #[test]
    fn pack_loader_rejects_luau_bytecode_and_control_bytes() {
        let rt = LuauRuntime::default();
        let bytecode = mlua::Compiler::new().compile("return 1").unwrap();
        assert!(bytecode[0] < b' ');
        let source = std::str::from_utf8(&bytecode).unwrap();
        assert!(rt.init_vm(source).is_err());
        assert!(rt.init_vm("\x01return 1").is_err());
        assert!(rt.init_vm("\treturn 1").is_ok());
    }

    fn test_theme() -> ResolvedTheme {
        crate::theme::ThemePack::vice_midnight().resolve()
    }

    fn render_menu(
        rt: &mut LuauRuntime,
        m: &VehicleMenuSnapshot,
        atlas: &mut SvgAtlasCache,
    ) -> Option<Vec<NativeArtworkAnchor>> {
        let radio = RadioSnapshot {
            active_hash: 88,
            playing_hash: Some(88),
            tuned_hash: Some(77),
            stations: vec![
                crate::state::RadioStationEntry { index: 0, hash: 77, name: "Alpha FM".into() },
                crate::state::RadioStationEntry { index: 1, hash: 88, name: "Beta FM".into() },
            ],
            ..Default::default()
        };
        rt.render_vehicle_menu(
            &crate::svg_atlas::tests::test_overlay(),
            &mut CustomFontCache::default(),
            atlas,
            FrameTiming::default(),
            PointerFrame::default(),
            &test_theme(),
            m,
            &radio,
        ).map(|(anchors, _)| anchors)
    }

    #[test]
    fn both_deck_views_share_frozen_spectrum() {
        let mut rt = LuauRuntime::default();
        rt.load_pack("spectrum", Path::new("."), 1, Some(r#"
            function on_render_vehicle_menu(ctx)
                local bands = ctx.vehicle_menu.spectrum
                assert(bands == ctx.radio.spectrum and #bands == 20 and table.isfrozen(bands))
                assert(bands[1] == 0.25 and bands[20] == 0.75)
                assert(viui.actions.vehicle_menu_step == nil)
                assert(not viui.actions.use_boost() and not viui.actions.cycle_wheel_slot(1))
                viui.actions.vehicle_menu_tab(2)
                viui.actions.vehicle_menu_select(4)
                viui.actions.vehicle_menu_primary()
                viui.actions.vehicle_cmd("engine_off")
                viui.actions.vehicle_cmd("window_down", 3)
                viui.actions.radio_toggle()
                return true
            end
        "#));
        let menu = crate::vehicle_menu::tests::snapshot(VehicleMenuTab::Radio);
        let mut radio = RadioSnapshot::default();
        radio.spectrum[0] = 0.25;
        radio.spectrum[19] = 0.75;
        let result = rt.render_vehicle_menu(
            &crate::svg_atlas::tests::test_overlay(), &mut CustomFontCache::default(),
            &mut SvgAtlasCache::default(), FrameTiming::default(), PointerFrame::default(),
            &test_theme(), &menu, &radio);
        assert_eq!(result.unwrap_or_else(|| panic!("{:?}", rt.last_error)).1, [
            LuauAction::VehicleMenu(MenuAction::Tab(2)),
            LuauAction::VehicleMenu(MenuAction::Select(4, None)),
            LuauAction::VehicleMenu(MenuAction::Primary),
            LuauAction::VehicleCmd(VehicleCommand::SetEngine(false)),
            LuauAction::VehicleCmd(VehicleCommand::SetWindow { index: 3, down: true }),
            LuauAction::RadioToggle,
        ]);
    }

    #[test]
    fn vehicle_menu_rejects_invalid_batches_and_unverified_stepping() {
        for invalid in [
            "vehicle_cmd('window_up', -1)", "vehicle_cmd('window_down', 4)",
            "vehicle_cmd('window_up', 0/0)", "vehicle_cmd('window_up', 0.1)",
            "vehicle_cmd('door_open', 6)", "vehicle_cmd('engine', nil)",
            "vehicle_cmd('lights', 1, 0)", "vehicle_cmd('unknown')",
            "vehicle_menu_step(1)", "vehicle_menu_tab(3)", "vehicle_menu_select(0)", "vehicle_menu_select(4, 77)", "activate_item()", "radio_tune(77, 1)",
        ] {
            let mut rt = LuauRuntime::default();
            let src = format!("function on_render_vehicle_menu(ctx) viui.config.set_wheel_fx(0.5, false, true) viui.actions.vehicle_cmd('engine') viui.actions.{invalid} return true end");
            rt.load_pack("p", Path::new("."), 1, Some(&src));
            let menu = crate::vehicle_menu::tests::snapshot(VehicleMenuTab::Vehicle);
            assert!(render_menu(&mut rt, &menu, &mut SvgAtlasCache::default()).is_none(), "{invalid}");
            assert!(rt.last_error.is_some(), "{invalid}");
            assert!(!rt.wheel_fx().free_cursor, "{invalid}");
            assert!(rt.draw_state.drain_actions().is_empty());
        }
    }

    #[test]
    fn vehicle_menu_handles_are_scoped_and_logo_matches_only_a_bound_hash() {
        let mut menu = crate::vehicle_menu::tests::snapshot(VehicleMenuTab::Radio);
        menu.carousel_hash = Some(77);
        for call in ["77, m.title, c.x,c.y,c.w,c.h, {1,1,1,0.5}", "77, c.x,c.y,c.w,c.h, {1,1,1,0.5}, m.title"] {
            let src = r#"
                function on_render_vehicle_menu(ctx)
                    local d,m = viui.draw,ctx.vehicle_menu
                    local c = m.cells[m.centered_cell]
                    assert(m.open and m.tab == "radio" and m.title == "Alpha FM")
                    assert(m.metadata.access_value == "Registered" and table.isfrozen(m.metadata))
                    assert(table.isfrozen(c) and not c.node_ptr and not c.texture_key)
                    assert(c.visible and c.centered and c.has_tex and not m.cells[1].visible)
                    assert(not d.carousel_icon(-1,c.x,c.y,c.w,c.h,1))
                    assert(not d.carousel_icon(1,c.x,c.y,c.w,c.h,1))
                    assert(not d.carousel_icon(c.id,0,0,c.w,c.h,1))
                    assert(m.playing_hash == 88 and m.playing_position == 2 and m.tuned_hash == 77 and m.tuned_position == 1)
                    assert(not d.radio_logo(m.title,c.x,c.y,c.w,c.h))
                    assert(not d.radio_logo(88,c.x,c.y,c.w,c.h))
                    assert(not d.radio_logo(77,0,0,c.w,c.h))
                    assert(d.radio_logo(CALL))
                    assert(not d.carousel_icon(c.id,c.x,c.y,c.w,c.h,1))
                    local next = m.cells[5]
                    assert(d.carousel_icon(next.id,next.x,next.y,next.w,next.h,1))
                    return true
                end"#
                .replace("CALL", call);
            let mut rt = LuauRuntime::default();
            rt.load_pack("p", Path::new("."), 1, Some(&src));
            let anchors = render_menu(&mut rt, &menu, &mut SvgAtlasCache::default())
                .unwrap_or_else(|| panic!("{:?}", rt.last_error));
            assert_eq!(anchors.len(), 2);
            assert_eq!(anchors[0].kind, NativeArtwork::StationLogo);
            assert_eq!(anchors[0].alpha, 0.5);
            assert_eq!(anchors[1].kind, NativeArtwork::CarouselIcon);
        }
    }

    #[test]
    fn vehicle_menu_logo_uses_atlas_when_native_destination_is_unavailable() {
        let temp = crate::test_support::TempDir::uncreated("viui_menu_atlas");
        let dir = temp.path().to_path_buf();
        std::fs::create_dir_all(dir.join("assets/radio")).unwrap();
        std::fs::write(
            dir.join("assets/radio/logos.svg"),
            r#"<svg><symbol id="st_0000004d"><path d="M1 1h16v16H1z"/></symbol></svg>"#,
        )
        .unwrap();
        let mut atlas = SvgAtlasCache::default();
        atlas.sync_pack(&crate::svg_atlas::tests::test_overlay(), &dir, 1, None, None);
        let mut rt = LuauRuntime::default();
        rt.load_pack(
            "p",
            &dir,
            1,
            Some(
                r#"
            function on_render_vehicle_menu(ctx)
                local d = viui.draw
                assert(d.radio_logo(77,0,0,18,18))
                assert(not d.radio_logo("unknown",0,0,18,18))
                return true
            end"#,
            ),
        );
        let menu = crate::vehicle_menu::tests::snapshot(VehicleMenuTab::Radio);
        assert_eq!(render_menu(&mut rt, &menu, &mut atlas), Some(vec![]), "{:?}", rt.last_error);
    }

    #[test]
    fn vehicle_menu_decline_or_error_discards_partial_artwork_and_actions() {
        let menu = crate::vehicle_menu::tests::snapshot(VehicleMenuTab::Vehicle);
        for end in ["return false", "error('declined')"] {
            let mut rt = LuauRuntime::default();
            let src = format!(
                r#"
                function on_render_vehicle_menu(ctx)
                    local c = ctx.vehicle_menu.cells[2]
                    assert(viui.draw.carousel_icon(c.id,c.x,c.y,c.w,c.h,1))
                    viui.actions.vehicle_cmd("engine")
                    viui.actions.radio_close()
                    {end}
                end"#
            );
            rt.load_pack("p", Path::new("."), 1, Some(&src));
            assert!(render_menu(&mut rt, &menu, &mut SvgAtlasCache::default()).is_none());
            assert_eq!(rt.last_error.is_some(), end.starts_with("error"), "{:?}", rt.last_error);
            assert!(rt.draw_state.drain_artwork_anchors().is_empty());
            assert!(rt.draw_state.drain_actions().is_empty());
            assert!(rt.draw_state.carousel.lock().unwrap().is_none());
        }
    }

    mod survival_cross {
        use super::*;

        fn render(mode: &str, setup: &str, checks: &str) {
            let lua = Lua::new();
            let hud = HudTelemetrySnapshot {
                ready: true,
                gameplay_active: true,
                health: 100,
                max_health: 100,
                armor: 50.0,
                stamina: 80.0,
                max_stamina: 80.0,
                focus_meter: 25.0,
                active_weapon_name: "Pistol".into(),
                active_max_clip: 12,
                active_loaded_rounds: Some(6),
                active_ammo_total: 1,
                ..Default::default()
            };
            let ctx = build_ctx_table(
                &lua,
                1280.0,
                720.0,
                FrameTiming::default(),
                PointerFrame::default(),
                false,
                &test_theme(),
                None,
                None,
                Some(&hud),
                Some(mode),
                None,
                None,
                &FrameWidgets::default(),
            )
            .unwrap();
            lua.globals().set("ctx", ctx).unwrap();
            lua.load(
                r#"
                h = ctx.hud
                assert(h.focus_active == false and h.weapon_icon == "pistol")
                h.active_weapon = "Unarmed"
                sectors, images, labels = {}, 0, 0
                ticks, bars, numbers, dividers = 0, {}, {}, 0
                local scale = ctx.screen.height / 1080
                viui = {
                    config = { set_wheel_fx = function() end },
                    fonts = { load = function() end },
                    draw = {
                        circle = function(_, _, radius, color, thick)
                            assert(radius > 0 and color[4] > 0)
                        end,
                        image = function() images += 1 end,
                        font_measure = function(_, text, size) return #text * size * 0.5 end,
                        font_text = function(_, x, y, text, size, color)
                            labels += 1
                            if color[1] > 0.9 then numbers[text] = math.round(size / scale) end
                        end,
                        rect = function(x, y, w, height, color)
                            if color[1] < 0.9 then return end
                            if math.round(height / scale) == 8 then
                                ticks += 1
                            else
                                local rh = math.round(height / scale * 10) / 10
                                assert(rh == 3 or rh == 2.5)
                                if rh == 3 then table.insert(bars, w) end
                            end
                        end,
                        line = function(x, y, x2, y2)
                            if x == x2 and y < y2 then
                                dividers += 1
                            end
                        end,
                        sector = function(x, y, ri, ro, a, b, color)
                            assert(a >= -math.pi * 0.38 - 1e-6 and a < b and math.abs(b - math.pi * 0.62) < 1e-6)
                            assert(math.abs(color[1] - color[3]) < 0.07)
                            local s = ctx.screen.height / 1080
                            table.insert(sectors, {ri / s, ro / s, (b - a) / math.pi, color[4]})
                        end,
                    },
                }
                function track(i, inner, outer, fraction)
                    local shadow, bg = sectors[i-1], sectors[i]
                    assert(shadow[1] < inner and shadow[2] > outer and shadow[4] > 0)
                    assert(math.abs(bg[1]-inner) < 1e-5 and math.abs(bg[2]-outer) < 1e-5)
                    assert(math.abs(bg[3]-1) < 1e-5 and math.abs(bg[4] - 0.18) < 1e-5)
                    if fraction > 0 then
                        local fill = sectors[i+1]
                        assert(fill[1] == bg[1] and fill[2] == bg[2] and fill[4] > bg[4])
                        assert(math.abs(fill[3]-fraction) < 1e-5)
                    end
                end
            "#,
            ).set_mode(mlua::ChunkMode::Text)
            .exec()
            .unwrap();
            lua.load(include_str!("../../../addons/viui-pack-survival-cross/packs/survival-cross/ui.luau")).set_mode(mlua::ChunkMode::Text)
                .exec()
                .unwrap();
            lua.load(setup).set_mode(mlua::ChunkMode::Text).exec().unwrap();
            lua.load("handled = on_render_hud(ctx)").set_mode(mlua::ChunkMode::Text).exec().unwrap();
            lua.load(checks).set_mode(mlua::ChunkMode::Text).exec().unwrap();
        }

        #[test]
        fn always_health_armor_and_stamina() {
            render(
                "Always",
                "h.health = 75",
                r#"
                assert(handled and #sectors == 6 and #bars == 2 and bars[1] == bars[2])
                track(2, 50, 58, 0.75)
                track(5, 42, 45.5, 0.5)
            "#,
            );
        }

        #[test]
        fn dynamic_idle() {
            render(
                "Dynamic",
                "",
                "assert(handled and #sectors == 0 and images == 0 and labels == 0 and #bars == 0 and ticks == 0)",
            );
        }

        #[test]
        fn dynamic_vitals_only() {
            render(
                "Dynamic",
                "h.show_vitals = true; h.focus = 110",
                r#"
                assert(handled and #sectors == 6)
                track(2, 50, 58, 1)
                track(5, 42, 45.5, 0.5)
                assert(#bars == 0)
            "#,
            );
        }

        #[test]
        fn unarmed_stamina_only() {
            render(
                "Dynamic",
                "h.show_stamina = true; h.stamina = 40",
                "assert(handled and #sectors == 0 and images == 0 and #bars == 2 and bars[2] == bars[1] / 2)",
            );
        }

        #[test]
        fn empty_armor_omits_track() {
            render(
                "Always",
                "h.armor = 0",
                "assert(handled and #sectors == 3 and bars[1] == bars[2]); track(2, 50, 58, 1)",
            );
        }

        #[test]
        fn zero_max_stamina() {
            render(
                "Always",
                "h.max_stamina = 0; h.max_health = 0",
                "assert(handled and #sectors == 5 and math.abs(bars[2]/bars[1]-0.8) < 1e-5); track(2, 50, 58, 0)",
            );
        }

        #[test]
        fn off_yields_to_stock() {
            render(
                "OFF",
                "",
                "assert(handled == false and #sectors == 0 and images == 0 and labels == 0 and #bars == 0 and ticks == 0)",
            );
        }

        #[test]
        fn armed_idle_respects_weapon_flag() {
            for visible in [true, false] {
                let count = u8::from(visible);
                render(
                    "Dynamic",
                    &format!("h.active_weapon = 'Pistol'; h.show_weapon = {visible}"),
                    &format!(
                        "assert(handled and #sectors == 0 and images == 2*{count} and labels == 4*{count} and ticks == 12*{count})"
                    ),
                );
            }
        }

        #[test]
        fn current_rounds_are_distinct_from_capacity_and_reserve() {
            for rounds in [0, 6, 25] {
                render(
                    "Always",
                    &format!(
                        "h.active_weapon = 'Pistol'; h.focus_active = true; if {rounds} ~= 6 then h.ammo_loaded = {rounds} end"
                    ),
                    &format!(
                        r#"
                        assert(handled and h.ammo_clip == 12 and ticks == math.min(12, math.max(12, {rounds})))
                        assert(numbers['{rounds}'] == 31 and numbers['1'] == 25 and dividers == 1)
                        assert(#bars == 2 and bars[2] == bars[1] * 0.25)
                    "#
                    ),
                );
            }
            render(
                "Always",
                "h.active_weapon = 'Pistol'; h.ammo_loaded = nil",
                "assert(handled and ticks == 0 and dividers == 0 and labels == 2 and numbers['1'] == 25)",
            );
        }

        #[test]
        fn active_equipment_adds_a_compact_icon_below_the_arc() {
            render(
                "Always",
                r#"
                h.active_weapon, h.weapon_icon = "Grenade", "explosive"
                local image = viui.draw.image
                viui.draw.image = function(path, x, y, width, height, color)
                    assert(path == "assets/explosive.png")
                    if images == 2 then
                        local s = ctx.screen.height / 1080
                        assert(y > ctx.screen.height - 77 * s and y + height < ctx.screen.height)
                        assert(width < 60 * s and color[1] == 1)
                    end
                    image()
                end
                "#,
                "assert(handled and images == 3 and #sectors == 6)",
            );
        }

        #[test]
        fn wheel_paints_directional_dots_and_activates_hovered_slot() {
            let script = concat!(
                r#"
                local viui = table.clone(viui)
                viui.draw = table.clone(viui.draw)
                local d, dots, carets, labels, images = viui.draw, {}, 0, {}, 0
                local circle, tri, text, img = d.circle, d.triangle, d.font_text, d.image
                d.circle = function(x, y, r, color, thick)
                    if thick == 0 and r < 4 then
                        table.insert(dots, x)
                    end
                    circle(x, y, r, color, thick)
                end
                d.triangle = function(...)
                    carets += 1
                    tri(...)
                end
                d.image = function(...)
                    images += 1
                    if img then return img(...) end
                    return true
                end
                d.font_text = function(font, x, y, label, ...)
                    labels[label] = true
                    text(font, x, y, label, ...)
                end
                "#,
                include_str!("../../../addons/viui-pack-survival-cross/packs/survival-cross/ui.luau"),
                r#"
                local render = on_render_wheel
                function on_render_wheel(ctx)
                    dots, carets, labels, images = {}, 0, {}, 0
                    assert(render(ctx))
                    local has_cycle_only = ctx.wheel.tab == "weapons"
                    local expected_dots = has_cycle_only and 9 or 6
                    local expected_carets = has_cycle_only and 5 or 4
                    assert(#dots == expected_dots, "expected " .. expected_dots .. " cycle dots, got " .. #dots)
                    assert(carets == expected_carets, "expected " .. expected_carets .. " carets, got " .. carets)
                    assert(labels.E and labels.R and labels["98"])
                    assert(not labels["4"], "cycle-only slot must never render bogus summed ammo count '4'")
                    if ctx.wheel.tab == "items" then
                        assert(labels["TOGGLE ITEM"] and labels.WEAPONS)
                    else
                        assert(labels["SWAP WEAPON"] and labels.ITEMS)
                    end
                    if ctx.wheel.color_icons then
                        assert(images == 0)
                    else
                        assert(images == (has_cycle_only and 6 or 4))
                    end
                    return true
                end
                "#
            );
            let mut rt = LuauRuntime::default();
            rt.load_pack(
                "survival-cross",
                &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons/viui-pack-survival-cross/packs/survival-cross"),
                1,
                Some(script),
            );
            for (tab, left, right) in [(QuickSelectTab::Weapons, 5, 1), (QuickSelectTab::Items, 7, 3)] {
                let mut qs = QuickSelectSnapshot {
                    open: true,
                    tab,
                    ..Default::default()
                };
                for i in [left, right] {
                    let slot = &mut qs.slots[i - 1];
                    slot.occupied = true;
                    slot.icon_kind = "pistol".into();
                    slot.sublabel = "30 / 68  (2 / 3)".into();
                    slot.count_text = "30".into();
                    slot.cycle_total = 3;
                    slot.cycle_index = 2;
                    slot.icon_node_ptr = 0x1000_0000 + i;
                }
                if tab == QuickSelectTab::Weapons {
                    let equip = &mut qs.slots[3];
                    equip.occupied = true;
                    equip.icon_kind = "equipment".into();
                    equip.sublabel = "(1 / 3)".into();
                    equip.count_text = String::new();
                    equip.cycle_index = 1;
                    equip.cycle_total = 3;
                    equip.icon_node_ptr = 0x1000_0004;
                }
                // Monochrome mode: zero native anchors, silhouettes drawn in overlay
                let (handled, actions, anchors_mono) = rt.render_wheel(
                    &crate::svg_atlas::tests::test_overlay(),
                    &mut CustomFontCache::default(),
                    &mut SvgAtlasCache::default(),
                    FrameTiming::default(),
                    PointerFrame {
                        x: 980.0,
                        y: 360.0,
                        wheel: -1,
                        ..Default::default()
                    },
                    true,
                    &test_theme(),
                    &qs,
                    &PromptsBarSnapshot::default(),
                    &HudTelemetrySnapshot::default(),
                    &RadioSnapshot::default(),
                    &VehicleSnapshot::default(),
                    false,
                );
                assert!(handled, "{:?}", rt.last_error);
                assert!(anchors_mono.is_empty(), "mono mode must not emit native anchors");
                assert_eq!(
                    actions,
                    [
                        LuauAction::SelectWheelSlot(right),
                        LuauAction::ActivateWheelSlot(right),
                    ]
                );

                // Color mode: native icon anchors emitted
                let (handled_c, _, anchors_color) = rt.render_wheel(
                    &crate::svg_atlas::tests::test_overlay(),
                    &mut CustomFontCache::default(),
                    &mut SvgAtlasCache::default(),
                    FrameTiming::default(),
                    PointerFrame {
                        x: 980.0,
                        y: 360.0,
                        ..Default::default()
                    },
                    false,
                    &test_theme(),
                    &qs,
                    &PromptsBarSnapshot::default(),
                    &HudTelemetrySnapshot::default(),
                    &RadioSnapshot::default(),
                    &VehicleSnapshot::default(),
                    true,
                );
                assert!(handled_c, "{:?}", rt.last_error);
                let expected_anchors = if tab == QuickSelectTab::Weapons { 3 } else { 2 };
                assert_eq!(anchors_color.len(), expected_anchors, "color mode must emit {expected_anchors} native anchors");
            }
        }
    }

    #[test]
    fn menu_keys_schema_is_frozen_and_defaults_to_false() {
        let lua = Lua::new();
        let keys = MenuKeys::default().table(&lua).unwrap();
        assert!(keys.is_readonly());
        assert_eq!(keys.clone().pairs::<String, bool>().count(), 11);
        for name in "up down left right enter back tab_prev tab_next delete r f8".split_whitespace() {
            assert!(!keys.get::<bool>(name).unwrap());
        }
    }

    #[test]
    fn radio_hook_reads_frozen_stations_favorites_and_surface_layout() {
        use crate::state::RadioStationEntry;
        let temp = crate::test_support::TempDir::uncreated("viui_radio_view");
        let dir = temp.path().to_path_buf();
        let mut panel = RadioPanel::new(&dir);
        panel.open = true;
        panel.toggle_favorite(0xfedcba98);
        panel.toggle_favorite(1);
        let mut layout = HudLayout::default();
        for elem in &mut layout.elements {
            if elem.id == "radio_panel" {
                elem.editor_box = [0.125, 0.25, 0.5, 0.5];
                elem.offset_x = 0.125;
            } else if elem.id == "hud_health" {
                elem.editor_box = [0.25, 0.5, 0.25, 0.125];
                elem.visible = false;
                elem.show_background = Some(true);
            }
        }
        let mut rt = LuauRuntime::default();
        let src = r#"
            function on_render_radio(ctx)
                assert(table.isfrozen(ctx.keys) and ctx.keys.enter and not ctx.keys.back)
                assert(not pcall(function() ctx.keys.enter = false end))
                local r, l = ctx.radio, ctx.layout
                assert(r.open and r.has_radio and r.radio_on and r.paused)
                assert(r.active_index == 9 and r.active_name == "Wave")
                assert(r.now_playing == "Track" and r.volume == 1)
                assert(r.track_time_s == 30 and r.track_duration_s == 90 and r.track_sound_hash == 0xffffffff)
                assert(r.rect == l.radio_panel and r.rect.x == 320 and r.rect.y == 180)
                assert(r.rect.w == 640 and r.rect.h == 360)
                for _, id in ipairs({"hud_health", "hud_armor", "hud_focus", "hud_stamina", "hud_wanted",
                                    "hud_money", "hud_weapon", "hud_prompts", "minimap", "radio_panel"}) do
                    local box = l[id]
                    assert(box.w > 0 and box.h > 0 and box.x >= 0 and box.y >= 0)
                    assert(table.isfrozen(box))
                end
                local h = l.hud_health
                assert(h.x == 320 and h.y == 360 and h.w == 320 and h.h == 90)
                assert(h.background and not h.visible and h.scale == 1 and not l.hud_vitals)
                assert(#r.stations == 3 and #r.favorites == 2)
                local s, f = r.stations[2], r.favorites[1]
                assert(s.index == 9 and s.hash == 0xfedcba98 and s.name == "Wave")
                assert(s.favorite and s.active and not r.stations[3].favorite)
                assert(f.active and f.hash == s.hash and f.name == s.name)
                assert(not r.stations[1].active and r.favorites[2].hash == 1 and not r.favorites[2].active)
                for _, t in ipairs({r, r.rect, r.stations, s, r.favorites, f, l}) do
                    assert(table.isfrozen(t) and not pcall(function() t.extra = true end))
                end
                if r.active_hash ~= 0 then assert(r.active_hash == s.hash) end
                return true
            end
        "#;
        rt.load_pack("radio", &dir, 1, Some(src));
        rt.set_keys(MenuKeys { enter: true, ..Default::default() });
        assert!(rt.has_radio_hook() && rt.status().has_radio_hook);
        rt.set_frame_widgets(Arc::new(layout), &panel);
        let mut radio = RadioSnapshot {
            has_radio: true,
            radio_on: true,
            paused: true,
            active_index: 9,
            active_hash: 0xfedcba98,
            now_playing: "Track".into(),
            volume: 1.5,
            track_time_s: 30.0,
            track_duration_s: 90.0,
            track_sound_hash: u32::MAX,
            stations: vec![
                RadioStationEntry { index: 0, hash: 1, name: "One".into() },
                RadioStationEntry { index: 9, hash: 0xfedcba98, name: "Wave".into() },
                RadioStationEntry { index: 10, hash: 2, name: "Two".into() },
            ],
            ..Default::default()
        };
        for hash in [0xfedcba98, 0] {
            radio.active_hash = hash;
            let (handled, actions) = rt.render_radio(
                &crate::svg_atlas::tests::test_overlay(), &mut CustomFontCache::default(),
                &mut SvgAtlasCache::default(), FrameTiming::default(), PointerFrame::default(),
                &test_theme(), &radio, &VehicleSnapshot::default(),
            );
            assert!(handled && actions.is_empty(), "{:?}", rt.last_error);
        }
        rt.load_pack("radio", &dir, 2, None);
        assert!(!rt.has_radio_hook() && !rt.status().has_radio_hook);
    }

    #[test]
    fn radio_library_frozen_validated_and_decline_discards() {
        let mut radio = RadioSnapshot {
            has_radio: true,
            radio_on: true,
            active_hash: u32::MAX,
            playing_hash: Some(u32::MAX),
            current_track_category_hash: 2,
            current_track_media_hash: 3,
            track_sound_hash: 3,
            playlist_id: Some("p1".into()),
            playlist_position: Some(1),
            ..Default::default()
        };
        let t = radio.current_song().unwrap();
        let lib = Arc::make_mut(&mut radio.library);
        lib.favorites.push(t.id.clone());
        lib.playlists.push(crate::radio_library::PlaylistEntry {
            id: "p1".into(),
            tracks: vec![t.id.clone(), t.id.clone()],
            ..Default::default()
        });
        lib.remember(t);
        for accepted in [true, false] {
            let mut rt = LuauRuntime::default();
            let src=r#"
                function on_render_radio(ctx)
                    local a,r=viui.actions,ctx.radio
                    local t,p=r.current_track,r.playlists[1]
                    assert(t.station_hash==4294967295 and t.is_favorite)
                    assert(t.id==r.song_favorites[1].id and p.track_ids[2]==t.id)
                    assert(p["repeat"]=="off" and not p.shuffle)
                    assert(r.playlist_position==1 and r.playlist_id=="p1" and r.playback_state=="idle")
                    for _,obj in ipairs({r,t,r.song_favorites,r.song_favorites[1],r.playlists,p,p.track_ids}) do
                        assert(table.isfrozen(obj))
                        assert(not pcall(function() obj[1]=false end))
                    end
                    a.radio_play_song("missing")
                    a.radio_playlist_play("missing",1)
                    a.radio_playlist_move(p.id,1,3)
                    a.radio_playlist_play(p.id,0)
                    a.radio_playlist_remove(p.id,1.5)
                    a.radio_playlist_remove(p.id,"1")
                    a.radio_playlist_add(p.id,"bad")
                    a.radio_playlist_rename(p.id,"  ")
                    a.radio_playlist_create(string.rep("x",97))
                    a.radio_playlist_repeat("bad")
                    a.radio_playlist_shuffle(1)
                    a.radio_playlist_stop(1)
                    a.radio_toggle_song_favorite()
                    a.radio_play_song(t.id)
                    a.radio_playlist_create("Mix")
                    a.radio_playlist_rename(p.id,"Name")
                    a.radio_playlist_add(p.id,t.id)
                    a.radio_playlist_move(p.id,1,2)
                    a.radio_playlist_remove(p.id,1)
                    a.radio_playlist_play(p.id,2)
                    a.radio_playlist_repeat("one")
                    a.radio_playlist_shuffle(true)
                    a.radio_playlist_stop()
                    return ACCEPTED
                end
            "#.replace("ACCEPTED",&accepted.to_string());
            rt.load_pack("radio", Path::new("."), 1, Some(&src));
            let (handled, actions) = rt.render_radio(
                &crate::svg_atlas::tests::test_overlay(),
                &mut CustomFontCache::default(),
                &mut SvgAtlasCache::default(),
                FrameTiming::default(),
                PointerFrame::default(),
                &test_theme(),
                &radio,
                &VehicleSnapshot::default(),
            );
            assert_eq!(handled, accepted, "{:?}", rt.last_error);
            if accepted {
                assert_eq!(actions.len(), 11, "{actions:?}");
                assert!(matches!(
                    &actions[5],
                    LuauAction::RadioCommand(RadioCommand::Library(LibraryCommand::Move(_, 0, 1)))
                ));
            } else {
                assert!(actions.is_empty());
            }
        }
    }

    #[test]
    fn radio_actions_validate_hash_index_seek_and_volume() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            function on_render_radio(ctx)
                local a = viui.actions
                a.radio_tune(0xfedcba98, 9)
                a.radio_tune(1)
                a.radio_tune(2, 0)
                a.radio_toggle()
                a.radio_pause_toggle()
                a.radio_prev_track()
                a.radio_next_track()
                a.radio_restart_track()
                a.radio_seek(-1)
                a.radio_seek(37.5)
                a.radio_set_volume(-2)
                a.radio_set_volume(0.75)
                a.radio_set_volume(2)
                a.radio_toggle_favorite(0xffffffff)
                a.radio_close()
                for _, invalid in ipairs({0/0, math.huge, -math.huge}) do
                    a.radio_set_volume(invalid)
                    a.radio_seek(invalid)
                end
                for _, invalid in ipairs({-1, 0/0, math.huge, 1.5, 4294967296}) do
                    a.radio_tune(invalid)
                    a.radio_tune(1, invalid)
                    a.radio_toggle_favorite(invalid)
                end
                a.radio_tune(0)
                a.radio_tune(1, 2147483648)
                a.radio_toggle_favorite(0)
                return true
            end
        "#;
        rt.load_pack("radio", Path::new("."), 1, Some(src));
        let (handled, actions) = rt.render_radio(
            &crate::svg_atlas::tests::test_overlay(), &mut CustomFontCache::default(),
            &mut SvgAtlasCache::default(), FrameTiming::default(), PointerFrame::default(),
            &test_theme(), &RadioSnapshot::default(), &VehicleSnapshot::default(),
        );
        assert!(handled, "{:?}", rt.last_error);
        use LuauAction::RadioCommand as Cmd;
        assert_eq!(actions, [
            Cmd(RadioCommand::TuneStation { hash: 0xfedcba98, index: Some(9) }),
            Cmd(RadioCommand::TuneStation { hash: 1, index: None }),
            Cmd(RadioCommand::TuneStation { hash: 2, index: Some(0) }),
            LuauAction::RadioToggle,
            Cmd(RadioCommand::TogglePause),
            Cmd(RadioCommand::PrevTrack),
            Cmd(RadioCommand::SkipTrack),
            Cmd(RadioCommand::RestartTrack),
            Cmd(RadioCommand::SeekTrack(0.0)),
            Cmd(RadioCommand::SeekTrack(37.5)),
            Cmd(RadioCommand::SetVolume(0.0)),
            Cmd(RadioCommand::SetVolume(0.75)),
            Cmd(RadioCommand::SetVolume(1.0)),
            LuauAction::RadioToggleFavorite(u32::MAX),
            LuauAction::RadioClose,
        ]);
    }

    #[test]
    fn declined_radio_hook_yields_click_to_stock_panel_without_leaking_actions() {
        let surface = crate::svg_atlas::tests::test_overlay();
        let layout = Arc::new(HudLayout::default());
        let [x, y, w, h] = layout.find("radio_panel").unwrap().screen_rect_px(surface.width, surface.height);
        let pointer = PointerFrame {
            left_pressed: true,
            x: x + w * 0.5,
            y: y + h - 67.0,
            ..Default::default()
        };
        let radio = RadioSnapshot { radio_on: true, track_duration_s: 120.0, ..Default::default() };
        let mut rt = LuauRuntime::default();
        let mut panel = RadioPanel::new(Path::new("."));
        panel.open = true;
        rt.set_frame_widgets(Arc::clone(&layout), &panel);
        for (generation, result) in ["false", "nil", "true", "absent"].into_iter().enumerate() {
            let src = format!("function on_render_radio(ctx) viui.actions.radio_close() return {result} end");
            rt.load_pack("radio", Path::new("."), generation as u64, (result != "absent").then_some(&src));
            let actions = crate::render_radio_panel(
                &mut rt, &mut panel, &surface, &mut CustomFontCache::default(),
                &mut SvgAtlasCache::default(), FrameTiming::default(), pointer,
                &layout, &test_theme(), &radio, &VehicleSnapshot::default(), true,
            );
            assert!(rt.last_error.is_none(), "{:?}", rt.last_error);
            if result == "true" {
                assert_eq!(actions, [LuauAction::RadioClose]);
            } else {
                assert!(matches!(actions.as_slice(), [LuauAction::RadioCommand(RadioCommand::SeekTrack(t))]
                    if (t - 60.0).abs() < 0.001), "{actions:?}");
            }
        }
    }

    #[test]
    fn hud_hook_reads_radio_metadata_and_draws_pack_assets() {
        use crate::state::RadioStationEntry;
        use std::fs;

        let temp = crate::test_support::TempDir::uncreated("viui_luau_atlas");
        let dir = temp.path().to_path_buf();
        fs::create_dir_all(dir.join("assets/radio")).unwrap();
        let mark = r#"<path d="M1 1h16v16H1z"/>"#;
        fs::write(
            dir.join("assets/icons.svg"),
            format!(r#"<svg><symbol id="star">{mark}</symbol></svg>"#),
        )
        .unwrap();
        fs::write(
            dir.join("assets/radio/logos.svg"),
            format!(r#"<svg><symbol id="st_fedcba98">{mark}</symbol><g id="wave_103_5_fm">{mark}</g></svg>"#),
        ).unwrap();
        fs::write(
            dir.join("mark.svg"),
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{mark}</svg>"#),
        )
        .unwrap();
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut atlas = SvgAtlasCache::default();
        atlas.sync_pack(&surface, &dir, 1, None, None);
        let mut rt = LuauRuntime::default();
        let src = r#"
            function on_render_hud(ctx)
                local a, d, r = viui.assets, viui.draw, ctx.radio
                assert(ctx.layout.hud_health.visible and ctx.layout.hud_armor.background == false)
                assert(ctx.layout.hud_stamina.y > ctx.layout.hud_focus.y)
                assert(r.active_hash == 0xfedcba98 and r.active_hex == "fedcba98")
                assert(r.active_slug == "wave_103_5_fm")
                assert(#r.stations == 2 and r.stations[1].hex == "00000001")
                local s = r.stations[2]
                assert(s.index == 9 and s.name == "Wave 103.5 FM")
                assert(s.hash == r.active_hash and s.hex == r.active_hex and s.slug == r.active_slug)
                assert(a.has_icon("star") and not a.has_icon("absent"))
                assert(a.has_radio_logo(s.hash) and a.has_radio_logo(s.hex))
                assert(a.has_radio_logo("st_fedcba98") and a.has_radio_logo("0xFEDCBA98"))
                assert(a.has_radio_logo(s.slug) and a.has_radio_logo(1, s.name))
                assert(not a.has_radio_logo(1) and not a.has_radio_logo("absent"))
                assert(d.icon("star", 0, 0, 16, 16))
                assert(d.svg("mark.svg", 0, 0, 16, 16, {1, 0, 0, 1}))
                assert(not d.svg("../mark.svg", 0, 0, 16, 16))
                assert(d.radio_logo(s.hash, 0, 0, 18, 18))
                assert(d.radio_logo(s.slug, 0, 0, 18, 18))
                assert(d.radio_logo(1, 0, 0, 18, 18, nil, s.name))
                assert(d.radio_logo(1, s.name, 0, 0, 18, 18, {1, 0, 0, 1}))
                assert(d.radio_logo(s.hash, s.name, 0, 0, 18, 18, {1, 1, 1, 1}))
                assert(not d.radio_logo(1, "absent", 0, 0, 18, 18, {1, 1, 1, 1}))
                return true
            end
        "#;
        rt.load_pack("test", &dir, 1, Some(src));
        let radio = RadioSnapshot {
            radio_on: true,
            active_index: 9,
            active_hash: 0xfedcba98,
            stations: vec![
                RadioStationEntry {
                    index: 0,
                    hash: 1,
                    name: "One".into(),
                },
                RadioStationEntry {
                    index: 9,
                    hash: 0xfedcba98,
                    name: "Wave 103.5 FM".into(),
                },
            ],
            ..RadioSnapshot::default()
        };
        let (handled, _) = rt.render_hud(
            &surface,
            &mut CustomFontCache::default(),
            &mut atlas,
            FrameTiming::default(),
            PointerFrame::default(),
            &test_theme(),
            &HudTelemetrySnapshot::default(),
            "test",
            &radio,
            &VehicleSnapshot::default(),
        );
        assert!(handled, "{:?}", rt.last_error);
        assert_eq!(rt.draw_state.atlas_ptr.load(Ordering::Acquire), 0);
    }

    #[test]
    fn showcase_minimap_frames_reach_luau_with_resolved_colors() {
        use crate::theme::ThemePack;
        let lua = Lua::new();
        let check: Function = lua
            .load(
                r#"
            return function(ctx, style)
                local f = ctx.theme.minimap_frame
                assert(#ctx.theme.success == 4)
                if style == "clean" then
                    for i, v in ipairs({165, 182, 161, 255}) do
                        assert(math.abs(ctx.theme.success[i] * 255 - v) < 0.001)
                    end
                end
                assert(f.style == style and f.enabled == (style ~= "none"))
                if style == "vignette_mask" then
                    assert(f.thickness == 2 and f.padding == 2 and f.corner_radius == 3)
                    assert(math.abs(f.inner_vignette - 0.30) < 0.0001)
                    for i, v in ipairs({220, 217, 208, 153}) do
                        assert(math.abs(f.border_color[i] * 255 - v) < 0.001)
                    end
                elseif style == "brackets" then
                    assert(f.thickness == 3 and f.padding == 3 and f.corner_radius == 0)
                    assert(f.corner_length == 22 and f.accent_ticks)
                    for i, v in ipairs({233, 233, 233, 255}) do
                        assert(math.abs(f.accent_color[i] * 255 - v) < 0.001)
                    end
                end
            end
        "#,
            ).set_mode(mlua::ChunkMode::Text)
            .eval()
            .unwrap();
        for (pack, style) in [
            (ThemePack::editorial(), "clean"),
            (ThemePack::ink_blade(), "vignette_mask"),
            (ThemePack::survival_cross(), "brackets"),
            (ThemePack::stock(), "none"),
        ] {
            let ctx = build_ctx_table(
                &lua,
                1280.0,
                720.0,
                FrameTiming::default(),
                PointerFrame::default(),
                false,
                &pack.resolve(),
                None,
                None,
                None,
                None,
                None,
                None,
                &FrameWidgets::default(),
            )
            .unwrap();
            check.call::<()>((ctx, style)).unwrap();
        }
    }

    #[test]
    fn minimap_hook_receives_surface_pixels_and_resolved_frame() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            function on_render_minimap(ctx)
                local m, f = ctx.minimap, ctx.theme.minimap_frame
                assert(ctx.surface.width == 1280 and ctx.surface.height == 720)
                assert(m.x == 40 and m.y == 520 and m.w == 220 and m.h == 160)
                assert(m.active and not m.expanded)
                assert(f.enabled and f.style == "double_bevel" and f.thickness == 8)
                assert(f.accent_ticks and f.padding == 2 and f.corner_length == 16)
                assert(f.corner_radius == 4 and f.glow_strength > 0 and f.inner_vignette > 0)
                assert(f.border_color[1] == 1 and f.accent_color[2] == ctx.theme.accent[2])
                return true
            end
        "#;
        rt.load_pack("map", Path::new("/tmp"), 1, Some(src));
        assert!(rt.has_minimap_hook(), "{:?}", rt.last_error);
        let lua = rt.lua.as_ref().unwrap();
        let mut pack = crate::theme::ThemePack::default();
        pack.minimap_frame.style = crate::theme::MinimapFrameStyle::DoubleBevel;
        pack.minimap_frame.thickness = 12.0;
        pack.minimap_frame.border_color = Some("#FF0000".into());
        let ctx = build_ctx_table(
            lua,
            1280.0,
            720.0,
            FrameTiming::default(),
            PointerFrame::default(),
            false,
            &pack.resolve(),
            None,
            None,
            None,
            None,
            None,
            None,
            &FrameWidgets::default(),
        )
        .unwrap();
        attach_minimap_table(
            lua,
            &ctx,
            MinimapViewContext {
                rect: Rect::new(40.0, 520.0, 220.0, 160.0),
                active: true,
                expanded: false,
            },
        )
        .unwrap();
        let func: Function = lua.globals().get("on_render_minimap").unwrap();
        assert!(func.call::<bool>(ctx).unwrap());
        rt.load_pack("map", Path::new("/tmp"), 2, None);
        assert!(!rt.has_minimap_hook());
    }

    #[test]
    fn luau_sandbox_blocks_os_io_and_path_traversal() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            assert(os == nil, "os must be nil in sandbox")
            assert(io == nil, "io must be nil in sandbox")
            assert(loadfile == nil, "loadfile must be nil in sandbox")
            function on_render_wheel(ctx)
                return viui.draw.image("../../../etc/passwd", 0, 0, 10, 10)
            end
        "#;
        rt.load_pack("test", Path::new("/tmp"), 1, Some(src));
        assert!(rt.has_wheel_hook(), "err={:?}", rt.last_error);
        let st = rt.draw_state.clone();
        assert!(st.resolve_pack_image("../secret.png").is_none());
        assert!(st.resolve_pack_image("/etc/passwd").is_none());
    }

    #[test]
    fn luau_infinite_loop_aborts_within_budget_without_hanging() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            while true do
                local x = 1 + 1
            end
        "#;
        rt.load_pack("loop-test", Path::new("/tmp"), 1, Some(src));
        assert!(!rt.has_wheel_hook());
        let err = rt.status().last_error.unwrap_or_default();
        assert!(
            err.contains("instruction budget"),
            "expected budget error, got: {err}"
        );
    }

    #[test]
    fn luau_wheel_hook_reads_quick_select_and_queues_actions() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            function on_render_wheel(ctx)
                if ctx.wheel.open and ctx.wheel.tab == "items" and ctx.wheel.center_title == "Baseball Cap" then
                    viui.actions.activate_item()
                    viui.actions.use_health()
                    return true
                end
                return false
            end
        "#;
        rt.load_pack("wheel-test", Path::new("/tmp"), 1, Some(src));
        assert!(rt.has_wheel_hook());
        let qs = QuickSelectSnapshot {
            open: true,
            tab: QuickSelectTab::Items,
            center_title: "Baseball Cap".into(),
            ..Default::default()
        };
        let prompts = PromptsBarSnapshot::default();
        let hud = HudTelemetrySnapshot::default();
        let radio = RadioSnapshot::default();
        let veh = VehicleSnapshot::default();
        let ctx = build_ctx_table(
            rt.lua.as_ref().unwrap(),
            1280.0,
            720.0,
            FrameTiming::default(),
            PointerFrame::default(),
            false,
            &test_theme(),
            Some(&qs),
            Some(&prompts),
            Some(&hud),
            None,
            Some(&radio),
            Some(&veh),
            &FrameWidgets::default(),
        )
        .unwrap();
        let func: Function = rt.lua.as_ref().unwrap().globals().get("on_render_wheel").unwrap();
        let handled: bool = func.call(ctx).unwrap();
        assert!(handled);
        let actions = rt.draw_state.drain_actions();
        assert_eq!(actions, vec![LuauAction::ActivateItem, LuauAction::UseHealth]);
    }

    #[test]
    fn luau_runtime_reloads_on_pack_generation_change() {
        let mut rt = LuauRuntime::default();
        rt.load_pack("p", Path::new("/tmp"), 1, Some("function on_render_wheel(ctx) return true end"));
        assert!(rt.has_wheel_hook());
        assert!(!rt.has_prompts_hook());
        rt.load_pack("p", Path::new("/tmp"), 2, Some("function on_render_prompts(ctx) return true end"));
        assert!(!rt.has_wheel_hook());
        assert!(rt.has_prompts_hook());
    }

    #[test]
    fn luau_pause_hook_reads_rows_and_dispatches_actions() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            function on_render_pause(ctx)
                assert(table.isfrozen(ctx.keys) and ctx.keys.enter and not ctx.keys.back)
                assert(not pcall(function() ctx.keys.enter = false end))
                assert(ctx.pause.page == "root" and ctx.pause.rows[1].kind == "mission")
                assert(ctx.pause.rows[1].action == nil and not ctx.pause.rows[1].actionable)
                if ctx.pause.rows[1].is_mission and ctx.pause.rows[1].label == "Retry Checkpoint" then
                    viui.actions.pause_row(ctx.pause.rows[1].index)
                    viui.actions.pause_nav("settings")
                    return true
                end
                return false
            end
        "#;
        rt.load_pack("pause-test", Path::new("/tmp"), 1, Some(src));
        assert!(rt.has_pause_hook());
        let rows = vec![PauseRowInfo {
            kind: PauseRowKind::Mission,
            grid_id: 0,
            game_action: None,
            grid_ptr: 0,
            item_ptr: 0,
            id: 1,
            label: "Retry Checkpoint".into(),
            event_hash: 0,
            flow_ctx: 0,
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
        }];
        let packs = vec![("ink-blade".into(), "Ink & Blade (Luau)".into(), true)];
        let pctx = PauseViewContext {
            page: "root",
            replace_stock: true,
            custom_settings: true,
            replace_wheel: true,
            hud_mode: "Dynamic",
            hud_active: true,
            active_pack_id: "ink-blade",
            active_pack_name: "Ink & Blade (Luau)",
            packs: &packs,
            live_rows: &rows,
            activity: None,
            game_available: [true, true, true],
        };
        let lua = rt.lua.as_ref().unwrap();
        let ctx = build_ctx_table(
            lua,
            1280.0,
            720.0,
            FrameTiming::default(),
            PointerFrame::default(),
            false,
            &test_theme(),
            None,
            None,
            None,
            None,
            None,
            None,
            &FrameWidgets { keys: MenuKeys { enter: true, ..Default::default() }, ..Default::default() },
        )
        .unwrap();
        attach_pause_table(lua, &ctx, &pctx).unwrap();
        let func: Function = lua.globals().get("on_render_pause").unwrap();
        let handled: bool = func.call(ctx).unwrap();
        assert!(handled);
        assert_eq!(
            rt.draw_state.drain_actions(),
            vec![
                LuauAction::PauseRowIndex(0),
                LuauAction::PauseNav("settings".into()),
            ]
        );
    }

    fn game_rows() -> [PauseRowInfo; 3] {
        let core = PauseRowInfo {
            kind: PauseRowKind::Core,
            grid_id: 1,
            game_action: None,
            grid_ptr: 0x11000,
            item_ptr: 0x12000,
            id: 0x2455_b2a6_770f_1a11,
            label: "Game".into(),
            event_hash: 0,
            flow_ctx: 0,
            flags_148: 0,
            enabled_153: true,
            vis_155: true,
            provider_available: None,
            accept_override_50: false,
            accept_stock_gate: None,
            accept_script_channel: None,
            accept_script_msg: None,
            has_accept_behavior: false,
            is_mission: false,
            is_danger: false,
        };
        [
            core.clone(),
            PauseRowInfo {
                kind: PauseRowKind::Spacer,
                label: String::new(),
                id: 0x1b31_c0ae_770f_1a11,
                ..core.clone()
            },
            PauseRowInfo {
                kind: PauseRowKind::GameSubdrawer,
                game_action: Some("save"),
                id: 0xeb64_30a1_770f_1a11,
                label: "Save".into(),
                event_hash: 0xeabf_d0d7,
                flow_ctx: 0x10000,
                ..core
            },
        ]
    }

    #[test]
    fn pause_mission_rows_filter_and_preserve_action_indices() {
        let lua = Lua::new();
        let ctx = lua.create_table().unwrap();
        let mut rows = game_rows().to_vec();
        let attach = |rows: &[PauseRowInfo]| {
            let mut view = game_context(rows);
            view.page = "root";
            attach_pause_table(&lua, &ctx, &view).unwrap();
            ctx.get::<Table>("pause").unwrap().get::<Table>("mission_rows").unwrap()
        };
        assert_eq!(attach(&rows).raw_len(), 0);
        let mission = PauseRowInfo {
            kind: PauseRowKind::Mission,
            grid_id: 0xe665_ba5f_770f_1a11,
            label: "Abort".into(),
            is_mission: true,
            is_danger: true,
            ..rows[0].clone()
        };
        rows.push(mission.clone());
        rows.push(PauseRowInfo { has_accept_behavior: true, ..mission.clone() });
        rows.push(PauseRowInfo { label: " ".into(), has_accept_behavior: true, ..mission.clone() });
        rows.push(PauseRowInfo { event_hash: 1, flow_ctx: 0x10000, ..mission });
        let live = attach(&rows);
        assert_eq!(live.raw_len(), 2);
        let first = live.get::<Table>(1).unwrap();
        assert_eq!(first.get::<usize>("index").unwrap(), 5);
        assert_eq!(first.get::<String>("label").unwrap(), "Abort");
        assert!(first.get::<bool>("is_danger").unwrap());
        assert_eq!(first.get::<String>("grid_id").unwrap(), "0xe665ba5f770f1a11");
        assert_eq!(live.get::<Table>(2).unwrap().get::<usize>("index").unwrap(), 7);
    }

    fn game_context(rows: &[PauseRowInfo]) -> PauseViewContext<'_> {
        PauseViewContext {
            page: "game",
            replace_stock: true,
            custom_settings: false,
            replace_wheel: false,
            hud_mode: "Stock",
            hud_active: false,
            active_pack_id: "game-test",
            active_pack_name: "Game",
            packs: &[],
            live_rows: rows,
            activity: None,
            game_available: [true, true, true],
        }
    }

    #[test]
    fn pause_activity_exposes_native_callback_and_preserves_zero_message() {
        let lua = Lua::new();
        let ctx = lua.create_table().unwrap();
        let mut row = crate::fwui_hooks::test_pause_core(0x2ca4_6cc2_770f_1a11);
        row.kind = PauseRowKind::Mission;
        row.label = "Quit".into();
        row.is_danger = true;
        row.has_accept_behavior = true;
        row.accept_script_channel = Some(0x6e3c_5c6b);
        row.accept_script_msg = Some(0);
        let activity = PauseActivitySnapshot {
            chapter: "Chapter 4".into(), title: "Party Hard".into(), actions: vec![row],
        };
        let mut page = game_context(&activity.actions);
        page.activity = Some(&activity);
        attach_pause_table(&lua, &ctx, &page).unwrap();
        lua.globals().set("ctx", ctx).unwrap();
        lua.load(r#"
            local a = ctx.pause.activity
            assert(a.active and a.chapter == "Chapter 4" and a.title == "Party Hard")
            local r = a.actions[1]
            assert(r.id == "0x2ca46cc2770f1a11" and r.label == "Quit" and r.index == 1)
            assert(r.actionable and r.is_danger and r.channel == 0x6e3c5c6b and r.msg == 0)
        "#).set_mode(mlua::ChunkMode::Text).exec().unwrap();
    }

    #[test]
    fn game_hook_exposes_read_only_rows_and_preserves_action_indices() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            function on_render_game(ctx)
                local p = ctx.pause
                assert(p.page == "game" and #p.rows == 3)
                assert(p.rows[1].kind == "core" and p.rows[1].actionable)
                assert(p.rows[1].enabled and p.rows[1].provider_available == nil)
                assert(p.rows[2].kind == "spacer" and not p.rows[2].actionable)
                assert(p.rows[2].action == nil)
                local save = p.rows[3]
                assert(save.kind == "game" and save.action == "save" and save.actionable)
                assert(save.index == 3 and not save.is_mission)
                assert(save.item_ptr == nil and save.grid_ptr == nil and save.flow_ctx == nil)
                assert(save.id == nil and save.event_hash == nil)
                assert(not pcall(function() save.action = "load" end))
                assert(not pcall(function() p.rows[1] = save end))
                assert(not pcall(function() p.page = "root" end))
                assert(not pcall(function() p.packs[1] = {} end))
                viui.actions.pause_row(save.index)
                return true
            end
        "#;
        rt.load_pack("game-test", Path::new("."), 1, Some(src));
        assert!(rt.has_game_hook() && rt.status().has_game_hook);
        assert!(!rt.has_pause_hook() && !rt.has_help_hook() && !rt.has_photo_hook());
        let rows = game_rows();
        let ctx = game_context(&rows);
        let (handled, actions) = rt.render_game(
            &crate::svg_atlas::tests::test_overlay(),
            &mut CustomFontCache::default(),
            &mut SvgAtlasCache::default(),
            FrameTiming::default(),
            PointerFrame::default(),
            &test_theme(),
            &ctx,
            &HudTelemetrySnapshot::default(),
            &RadioSnapshot::default(),
            &VehicleSnapshot::default(),
        );
        assert!(handled, "{:?}", rt.last_error);
        assert_eq!(actions, [LuauAction::PauseRowIndex(2)]);
    }

    #[test]
    fn help_and_photo_hooks_expose_only_read_only_snapshot_fields() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            local function check_fields(t, expected)
                for k, v in pairs(t) do assert(expected[k] == v) end
                for k, v in pairs(expected) do assert(t[k] == v) end
                assert(not pcall(function() t.active = false end))
            end
            function on_render_help(ctx)
                assert(ctx.pause == nil and ctx.photo == nil)
                local cats = ctx.help.categories
                check_fields(ctx.help, {
                    active = true, app_hash = 0xba9bb6f6, page_id = "0x5b0f413eba9bb6f6",
                    vm_attached = true, source_count = 3, primary_count = 2,
                    detail_count = 4, effective_detail_count = 5, entry_count = 6,
                    primary_index = 1, secondary_index = -1, derived_index = 7,
                    title_hash = 0xffffffff, title = "Controls",
                    description_hash = 0, description = "", categories = cats,
                    sections = ctx.help.sections, articles = ctx.help.articles, runs = ctx.help.runs,
                })
                assert(#cats == 1 and not pcall(function() cats[1] = nil end))
                check_fields(cats[1], {source_index = 2, active = false, id = 12, label_hash = 30, label = "Camera"})
                return true
            end
            function on_render_photo(ctx)
                assert(ctx.pause == nil and ctx.help == nil)
                local f = ctx.photo.filter
                check_fields(ctx.photo, {
                    active = true, clock = ctx.photo.clock, last_active_stamp = 5,
                    activity_delta = 0xffffffff, take_status_fallback = -7,
                    filter = f, ui_hidden = false, active_tab = 0, tab_count = 0,
                    tab_title = "", description = "", toast_visible = false, toast_text = "",
                    rows = ctx.photo.rows, prompts = ctx.photo.prompts,
                })
                if ctx.photo.clock == 4 then
                    check_fields(f, {
                        transitioning = true, progress = 0.25, duration_ms = 80,
                        f00 = 1, f04 = 2, f08 = 3, f0c = 4, f10 = 5, f14 = 6, f1c = 8,
                    })
                    assert(f.f18 == nil and not pcall(function() f.f18 = 7 end))
                elseif ctx.photo.clock == 3 then
                    assert(f.f18 == 7 and not f.transitioning and f.duration_ms == nil)
                else
                    assert(ctx.photo.clock == 2 and f == nil)
                end
                return false
            end
        "#;
        rt.load_pack("submenu-test", Path::new("."), 1, Some(src));
        assert!(rt.has_help_hook() && rt.status().has_help_hook);
        assert!(rt.has_photo_hook() && rt.status().has_photo_hook);
        assert!(!rt.has_game_hook());
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let help = HelpSnapshot {
            active: true,
            app_hash: 0xba9b_b6f6,
            page_id: 0x5b0f_413e_ba9b_b6f6,
            vm_attached: true,
            source_count: 3,
            primary_count: 2,
            detail_count: 4,
            effective_detail_count: 5,
            entry_count: 6,
            primary_index: 1,
            secondary_index: -1,
            derived_index: 7,
            title_hash: u32::MAX,
            title: "Controls".into(),
            categories: vec![HelpCategorySnapshot {
                source_index: 2,
                id: 12,
                label_hash: 30,
                label: "Camera".into(),
            }],
            ..HelpSnapshot::default()
        };
        let (handled, actions) = rt.render_help(
            &surface,
            &mut fonts,
            &mut atlas,
            FrameTiming::default(),
            PointerFrame::default(),
            &test_theme(),
            help,
        );
        assert!(handled && actions.is_empty(), "{:?}", rt.last_error);
        let moving = PhotoFilterSnapshot {
            transitioning: true,
            progress: 0.25,
            duration_ms: Some(80),
            f00: 1.0,
            f04: 2.0,
            f08: 3.0,
            f0c: 4.0,
            f10: 5.0,
            f14: 6.0,
            f18: None,
            f1c: 8.0,
        };
        let idle = PhotoFilterSnapshot {
            transitioning: false,
            duration_ms: None,
            f18: Some(7.0),
            ..moving
        };
        for (clock, filter) in [(4, Some(moving)), (3, Some(idle)), (2, None)] {
            let (handled, actions) = rt.render_photo(
                &surface,
                &mut fonts,
                &mut atlas,
                FrameTiming::default(),
                PointerFrame::default(),
                &test_theme(),
                PhotoTelemetrySnapshot {
                    active: true,
                    clock,
                    last_active_stamp: 5,
                    activity_delta: u32::MAX,
                    take_status_fallback: -7,
                    filter,
                    selected_row: -1,
                    ..PhotoTelemetrySnapshot::default()
                },
            );
            assert!(!handled && actions.is_empty());
            assert!(rt.last_error.is_none(), "{:?}", rt.last_error);
        }
        assert_eq!(rt.status().frames_rendered, 1);
        rt.load_pack("stock", Path::new("."), 2, None);
        assert!(!rt.has_game_hook() && !rt.has_help_hook() && !rt.has_photo_hook());
    }

    #[test]
    fn scripted_dismissal_requires_literal_true_and_never_takes_focus() {
        for value in ["true", "false", "nil", "1", "'yes'"] {
            let mut rt = LuauRuntime::default();
            let src = format!(r#"
                function on_render_saveload(ctx) return true end
                function on_saveload_dismiss_confirm()
                    viui.config.set_wheel_fx(0.5, false, true)
                    viui.actions.pause_resume()
                    return {value}
                end
            "#);
            rt.load_pack("test", Path::new("."), 1, Some(&src));
            assert_eq!(rt.dismiss_saveload_confirm(), Ok(value == "true"));
            assert!(!rt.wheel_fx().free_cursor);
            assert!(rt.draw_state.drain_actions().is_empty());
        }
    }

    #[test]
    fn only_explicit_true_commits_hook_actions_and_focus() {
        for end in ["return true", "return false", "return nil", "return 1", "error('failed')"] {
            let mut rt = LuauRuntime::default();
            let src = format!(r#"
                function on_render_wheel(ctx)
                    viui.config.set_wheel_fx(0.5, false, true)
                    viui.actions.activate_item()
                    {end}
                end
            "#);
            rt.load_pack("transaction", Path::new("."), 1, Some(&src));
            let (handled, actions, anchors) = rt.render_wheel(
                &crate::svg_atlas::tests::test_overlay(), &mut CustomFontCache::default(),
                &mut SvgAtlasCache::default(), FrameTiming::default(), PointerFrame::default(),
                false, &test_theme(), &QuickSelectSnapshot::default(), &PromptsBarSnapshot::default(),
                &HudTelemetrySnapshot::default(), &RadioSnapshot::default(), &VehicleSnapshot::default(), false,
            );
            let accepted = end == "return true";
            assert_eq!(handled, accepted, "{end}");
            assert_eq!(rt.wheel_accepted, accepted);
            assert_eq!(rt.wheel_fx().free_cursor, accepted);
            assert_eq!(actions, if accepted { vec![LuauAction::ActivateItem] } else { vec![] });
            assert!(anchors.is_empty() && rt.draw_state.drain_actions().is_empty());
            assert_eq!(rt.last_error.is_some(), end.starts_with("error"));
        }
    }

    #[test]
    fn help_unknown_symbol_keeps_tag_with_canonical_info_glyph() {
        let lua = Lua::new();
        let ctx = lua.create_table().unwrap();
        attach_help_table(&lua, &ctx, HelpSnapshot {
            raw_description: "~ICON_UNLISTED~".into(), ..Default::default()
        }).unwrap();
        lua.globals().set("ctx", ctx).unwrap();
        lua.load(r#"
            local icon = ctx.help.runs[1][1]
            assert(icon.icon_id == "info" and icon.raw_tag == "ICON_UNLISTED")
            assert(icon.label == "Unlisted")
        "#).set_mode(mlua::ChunkMode::Text).exec().unwrap();
    }

    #[test]
    fn help_runs_keep_raw_description_and_empty_paragraphs() {
        let lua = Lua::new();
        let ctx = lua.create_table().unwrap();
        let raw = "Use ~KEY_E~~n~~n~~BLIP_STYLE_VEH_STAT_FUEL_HI~";
        attach_help_table(&lua, &ctx, HelpSnapshot {
            description: raw.into(),
            ..Default::default()
        }).unwrap();
        lua.globals().set("ctx", ctx).unwrap();
        lua.load(r#"
            local h = ctx.help
            assert(h.description == "Use ~KEY_E~~n~~n~~BLIP_STYLE_VEH_STAT_FUEL_HI~")
            assert(#h.runs == 3 and #h.runs[2] == 0)
            assert(h.runs[1][1].text == "Use " and h.runs[1][2].kind == "keycap")
            local icon = h.runs[3][1]
            assert(icon.kind == "icon" and icon.icon_id == "fuel" and icon.label == "Fuel")
            assert(icon.raw_tag == "BLIP_STYLE_VEH_STAT_FUEL_HI")
            assert(not pcall(function() icon.label = "changed" end))
            assert(not pcall(function() h.runs[3][1] = nil end))
            assert(not pcall(function() h.runs[1] = nil end))
        "#).set_mode(mlua::ChunkMode::Text).exec().unwrap();
    }

    #[test]
    fn pengvin_hook_dispatches_hash_and_rejects_value_writes() {
        let mut rt = LuauRuntime::default();
        assert!(!rt.has_pengvin_hook());
        rt.load_pack("pengvin-test", Path::new("/tmp"), 1, Some(r#"
            function on_render_pengvin(ctx)
                local row = ctx.settings.sections[1].items[1]
                viui.actions.settings_set_bool(row.id, true)
                viui.actions.settings_trigger(row.id)
                return true
            end
        "#));
        assert!(rt.has_pengvin_hook() && !rt.has_settings_hook());
        let snap = SettingsSnapshot {
            is_pengvin: true,
            sections: vec![crate::custom_settings::SettingsSectionInfo {
                title: String::new(),
                items: vec![crate::custom_pengvin::test_action(42)],
            }],
            ..Default::default()
        };
        let (handled, actions) = rt.render_pengvin(
            &crate::svg_atlas::tests::test_overlay(),
            &mut CustomFontCache::default(),
            &mut SvgAtlasCache::default(),
            FrameTiming::default(),
            PointerFrame::default(),
            &test_theme(),
            &snap,
        );
        assert!(handled, "{:?}", rt.last_error);
        assert_eq!(actions, [LuauAction::SettingsMutation(
            SettingsMutation::TriggerPengvinAction { action_hash: 42 }
        )]);
    }

    #[test]
    fn pengvin_luau_matches_stepper_label_and_one_based_large_selection() {
        let lua = Lua::new();
        let ctx = lua.create_table().unwrap();
        let mut item = crate::custom_pengvin::test_action(0);
        item.kind = SettingValueKind::Int { val: 40, min: 0, max: 40, step: 1 };
        item.options = (0..=40).map(|i| format!("Label {i}")).collect();
        item.option_count = 41;
        item.selected_option = 40;
        item.live_value = "Current".into();
        let mut snap = SettingsSnapshot {
            is_pengvin: true,
            sections: vec![crate::custom_settings::SettingsSectionInfo {
                title: String::new(), items: vec![item],
            }],
            ..Default::default()
        };
        let rt = LuauRuntime::default();
        for expected in ["Current", "Label 40"] {
            attach_settings_table(&lua, &ctx, &snap, &rt.draw_state).unwrap();
            let settings: Table = ctx.get("settings").unwrap();
            let rows: Table = settings.get::<Table>("sections").unwrap().get(1).unwrap();
            let row: Table = rows.get::<Table>("items").unwrap().get(1).unwrap();
            assert_eq!(row.get::<String>("value_label").unwrap(), expected);
            assert_eq!(row.get::<usize>("selected_option").unwrap(), 41);
            assert_eq!(row.get::<Table>("options").unwrap().raw_len(), 41);
            assert_eq!(row.get::<i32>("value_num").unwrap(), 40);
            assert!(!row.contains_key("ptr").unwrap());
            snap.sections[0].items[0].live_value.clear();
        }
    }

    #[test]
    fn luau_settings_hook_resolves_safe_item_ids_without_raw_pointers() {
        let mut rt = LuauRuntime::default();
        let src = r#"
            function on_render_settings(ctx)
                local it = ctx.settings.sections[1].items[1]
                viui.actions.settings_set_bool(it.id, not it.value_bool)
                viui.actions.settings_set_bool(999, true)
                viui.actions.settings_restore_focused(it.id)
                viui.actions.settings_restore_focused(999)
                viui.actions.settings_restore_defaults()
                return true
            end
        "#;
        rt.load_pack("settings-test", Path::new("/tmp"), 1, Some(src));
        assert!(rt.has_settings_hook());
        let snap = SettingsSnapshot {
            vm_ptr: 0x20000,
            active_tab: 0,
            is_pengvin: false,
            tabs: vec![crate::custom_settings::SettingsTabInfo {
                index: 0,
                id: 1,
                label: "Game".into(),
                ..Default::default()
            }],
            sections: vec![crate::custom_settings::SettingsSectionInfo {
                title: "HUD".into(),
                items: vec![crate::custom_settings::SettingItemInfo {
                    native: Default::default(),
                    ptr: 0x1234_5678,
                    action_hash: 0,
                    template_hash: 0,
                    format_hash: 0,
                    alt_format_hash: 0,
                    converter_vt_rva: 0,
                    state: 0,
                    disabled: false,
                    disabled_reason: String::new(),
                    is_64bit: false,
                    is_u8: false,
                    raw_fields: [0; 5],
                    title: "Subtitles".into(),
                    desc: "Show subtitles".into(),
                    display_value: "Off".into(),
                    live_value: "Off".into(),
                    options: vec!["Off".into(), "On".into()],
                    option_count: 2,
                    selected_option: 0,
                    kind: SettingValueKind::Bool(false),
                }],
            }],
        };
        let lua = rt.lua.as_ref().unwrap();
        let ctx = build_ctx_table(
            lua,
            1280.0,
            720.0,
            FrameTiming::default(),
            PointerFrame::default(),
            false,
            &test_theme(),
            None,
            None,
            None,
            None,
            None,
            None,
            &FrameWidgets::default(),
        )
        .unwrap();
        attach_settings_table(lua, &ctx, &snap, &rt.draw_state).unwrap();
        let func: Function = lua.globals().get("on_render_settings").unwrap();
        let handled: bool = func.call(ctx).unwrap();
        assert!(handled);
        assert_eq!(
            rt.draw_state.drain_actions(),
            vec![LuauAction::SettingsMutation(SettingsMutation::SetBool {
                ptr: 0x1234_5678,
                value: true,
            }), LuauAction::SettingsRestoreFocused(Some(0x1234_5678)),
                LuauAction::SettingsRestoreFocused(None)]
        );
    }

    // Font metrics affect hit targets. Render the installed pack, including
    // shared assets that are intentionally absent from its source directory.
    fn installed_ink_dir() -> PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../addons/viui-pack-ink-blade/packs/ink-blade")
    }

    fn ink_blade_runtime() -> LuauRuntime {
        let mut rt = LuauRuntime::default();
        rt.load_pack(
            "ink-blade",
            &installed_ink_dir(),
            1,
            Some(include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/ui.luau")),
        );
        assert!(rt.last_error.is_none(), "err={:?}", rt.last_error);
        rt
    }

    #[test]
    fn ink_blade_script_loads_and_exports_pause_and_settings_hooks() {
        let rt = ink_blade_runtime();
        assert!(rt.has_pause_hook());
        assert!(rt.has_settings_hook());
        assert!(rt.has_game_hook());
        assert!(rt.has_help_hook());
        assert!(rt.has_photo_hook());
    }

    #[test]
    fn ink_blade_settings_focus_and_drag_use_one_dark_on_paper_row() {
        use crate::custom_settings::{SettingsSectionInfo, SettingsTabInfo};
        let script = concat!(
            r#"
            local viui = table.clone(viui)
            viui.draw = table.clone(viui.draw)
            local d, seen, brushes, strokes = viui.draw
            local text, image, line = d.font_text, d.image_3slice, d.line
            d.font_text = function(font, x, y, label, size, color, ...)
                seen[label] = color[1]
                text(font, x, y, label, size, color, ...)
            end
            d.image_3slice = function(path, ...)
                assert(path == "assets/brush_row.png")
                brushes += 1
                return image(path, ...)
            end
            d.line = function(x, y, x2, y2, color, ...)
                if x < 720 and color[1] < 0.1 then strokes += 1 end
                line(x, y, x2, y2, color, ...)
            end
            "#,
            include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/ui.luau"),
            r#"
            local render = on_render_settings
            function on_render_settings(ctx)
                seen, brushes, strokes = {}, 0, 0
                assert(render(ctx) and brushes == 1 and seen.Locked > 0.4)
                if ctx.time.frame == 0 or ctx.settings.active_tab == 2 then
                    assert(seen.Invert < 0.1 and seen.Off < 0.1 and seen.Speed > 0.8)
                else
                    assert(seen.Invert > 0.8 and seen.Speed < 0.1 and seen["50"] < 0.1)
                    assert(strokes == 3)
                end
                return true
            end
            "#
        );
        let mut rt = LuauRuntime::default();
        rt.load_pack(
            "ink-blade",
            &installed_ink_dir(),
            1,
            Some(script),
        );
        let mut toggle = crate::custom_pengvin::test_action(0);
        toggle.title = "Invert".into();
        toggle.kind = SettingValueKind::Bool(false);
        let mut disabled = toggle.clone();
        disabled.title = "Locked".into();
        disabled.disabled = true;
        let mut slider = toggle.clone();
        slider.title = "Speed".into();
        slider.kind = SettingValueKind::IntSlider {
            val: 50,
            min: 0,
            max: 100,
            step: 1,
        };
        let mut snap = SettingsSnapshot {
            tabs: vec![
                SettingsTabInfo {
                    index: 0,
                    id: 1,
                    label: "Controls".into(),
                    ..Default::default()
                },
                SettingsTabInfo {
                    index: 1,
                    id: 2,
                    label: "Camera".into(),
                    ..Default::default()
                },
            ],
            sections: vec![SettingsSectionInfo {
                title: String::new(),
                items: vec![disabled, toggle, slider],
            }],
            ..Default::default()
        };
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        for (frame, x, y, down, value) in [
            (0, 0.0, 0.0, false, None),
            (0, 489.92, 252.0, false, None),
            (1, 489.92, 252.0, true, Some(50)),
            (2, 680.0, 252.0, true, Some(100)),
            (3, 0.0, 0.0, false, None),
            (4, 0.0, 0.0, false, None),
        ] {
            snap.active_tab = usize::from(frame == 4);
            let (handled, actions) = rt.render_settings(
                &crate::svg_atlas::tests::test_overlay(),
                &mut fonts,
                &mut atlas,
                FrameTiming {
                    frame,
                    ..Default::default()
                },
                PointerFrame {
                    x,
                    y,
                    left_pressed: frame == 1,
                    left_down: down,
                    ..Default::default()
                },
                &test_theme(),
                &snap,
            );
            assert!(handled, "frame {frame}: {:?}", rt.last_error);
            let expected = value.map(|value| {
                LuauAction::SettingsMutation(SettingsMutation::SetInt {
                    ptr: 0x12345678,
                    value,
                })
            });
            assert_eq!(actions, expected.into_iter().collect::<Vec<_>>());
        }
    }

    #[test]
    fn ink_blade_pause_renders_activity_and_routes_only_enabled_live_indices() {
        let script = concat!(
            r#"
            local viui = table.clone(viui)
            viui.draw = table.clone(viui.draw)
            local draw, seen = viui.draw.font_text, {}
            viui.draw.font_text = function(font, x, y, label, size, color, align)
                if x < 700 then
                    seen[label] = { y = y, color = color }
                    if font == "serif" then
                        assert(viui.draw.font_measure(font, label, size) <= 598)
                        seen.fitted = string.sub(label, -3) == "..."
                    end
                end
                draw(font, x, y, label, size, color, align)
            end
            "#,
            include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/ui.luau"),
            r#"
            local render = on_render_pause
            function on_render_pause(ctx)
                seen = {}
                assert(render(ctx))
                local a = ctx.pause.activity
                if not a.active then
                    assert(seen.Mission and seen["No active activity"] and not seen.Quit)
                    assert(seen.COMMAND.color[1] < 0.1 and seen.MAP.color[1] > 0.6)
                    assert(seen["Resume Game"].color[1] < 0.1 and seen.ESC.color[1] < 0.1)
                elseif ctx.pointer.wheel ~= 0 then
                    assert(seen["Active Theme Pack"].y < 642)
                else
                    assert(not seen["No active activity"] and seen["Chapter 4"])
                    if #a.title > 100 then
                        assert(seen.fitted)
                    else
                        assert(seen["Chapter 4"].y < seen[a.title].y and seen[a.title].y < seen.Retry.y)
                    end
                    assert(seen.Retry.y < seen.Disabled.y and seen.Disabled.y < seen.Missing.y)
                    assert(seen.Missing.y < seen.Quit.y)
                    assert(seen.Disabled.color[4] < 0.5 and seen.Missing.color[4] < 0.5)
                    assert(a.actions[4].msg == 0 and a.actions[4].index == 6)
                    if not ctx.pointer.left_pressed then
                        assert(seen.Quit.color[1] > seen.Quit.color[2] and seen.EXIT)
                    end
                end
                return true
            end
            "#
        );
        let mut rt = LuauRuntime::default();
        rt.load_pack(
            "ink-blade",
            &installed_ink_dir(),
            1,
            Some(script),
        );
        let mission = |id, label: &str, enabled| PauseRowInfo {
            kind: PauseRowKind::Mission,
            is_mission: true,
            has_accept_behavior: enabled,
            label: label.into(),
            ..crate::fwui_hooks::test_pause_core(id)
        };
        let mut activity = PauseActivitySnapshot {
            chapter: "Chapter 4".into(),
            title: "Party Hard".into(),
            actions: vec![
                mission(1, "Retry", true),
                mission(2, "Disabled", false),
                mission(3, "Missing", true),
                PauseRowInfo {
                    is_danger: true,
                    accept_script_channel: Some(0x6e3c_5c6b),
                    accept_script_msg: Some(0),
                    ..mission(4, "Quit", true)
                },
            ],
        };
        let rows = [
            crate::fwui_hooks::test_pause_core(5),
            activity.actions[0].clone(),
            crate::fwui_hooks::test_pause_core(6),
            activity.actions[1].clone(),
            crate::fwui_hooks::test_pause_core(7),
            activity.actions[3].clone(),
        ];
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let mut render =
            |activity: Option<&PauseActivitySnapshot>, y: f32, wheel, expected: Option<usize>| {
                let mut page = game_context(&rows);
                page.page = "root";
                page.activity = activity;
                let (handled, actions) = rt.render_pause(
                    &surface,
                    &mut fonts,
                    &mut atlas,
                    FrameTiming::default(),
                    PointerFrame {
                        x: 180.0,
                        y,
                        wheel,
                        left_pressed: y > 0.0,
                        ..Default::default()
                    },
                    &crate::theme::ThemePack::ink_blade().resolve(),
                    &page,
                    &HudTelemetrySnapshot::default(),
                    &RadioSnapshot::default(),
                    &VehicleSnapshot::default(),
                );
                assert!(handled, "{:?}", rt.last_error);
                assert_eq!(
                    actions,
                    expected
                        .into_iter()
                        .map(LuauAction::PauseRowIndex)
                        .collect::<Vec<_>>()
                );
            };
        render(None, 0.0, 0, None);
        render(Some(&activity), 0.0, 0, None);
        for (y, expected) in [(195.0, Some(1)), (243.0, None), (291.0, None), (339.0, Some(5))] {
            render(Some(&activity), y, 0, expected);
        }
        activity.title = "Übergröße ".repeat(32);
        render(Some(&activity), 0.0, 0, None);
        // Scrolling to the end includes both header lines in the scroll distance.
        render(Some(&activity), 100.0, -10, Some(5));
    }

    #[test]
    fn alert_snapshot_is_frozen_and_queues_responses() {
        let mut rt = LuauRuntime::default();
        rt.load_pack(
            "test",
            Path::new("."),
            1,
            Some(
                r#"
                function on_render_alert(ctx)
                    local alert = ctx.alert
                    assert(table.isfrozen(alert))
                    assert(alert.active and alert.title == "Title" and alert.body == "Body")
                    assert(alert.confirm_label == "Yes" and alert.cancel_label == "No")
                    assert(alert.has_cancel and alert.hold_mask == 0)
                    assert(table.isfrozen(alert.button_hashes) and #alert.button_hashes == 5)
                    assert(alert.button_hashes[1] == 11 and alert.button_hashes[2] == 22)
                    local fields = 0
                    for _, value in pairs(alert) do
                        assert(type(value) ~= "userdata")
                        fields += 1
                    end
                    assert(fields == 8 and alert.handle == nil and alert.ptr == nil)
                    viui.actions.alert_confirm()
                    viui.actions.alert_cancel()
                    return true
                end
                "#,
            ),
        );
        assert!(rt.has_alert_hook() && rt.status().has_alert_hook);
        let (handled, actions) = rt.render_alert(
            &crate::svg_atlas::tests::test_overlay(),
            &mut CustomFontCache::default(),
            &mut SvgAtlasCache::default(),
            FrameTiming::default(),
            PointerFrame::default(),
            &test_theme(),
            &AlertModalSnapshot {
                active: true,
                handle: crate::fwui_hooks::AlertHandle::Manager(u64::MAX),
                prompt_actions: None,
                title: "Title".into(),
                body: "Body".into(),
                confirm_label: "Yes".into(),
                cancel_label: "No".into(),
                has_cancel: true,
                button_hashes: [11, 22, 0, 0, 0],
                hold_mask: 0,
                auto_dismiss: false,
            },
        );
        assert!(handled, "{:?}", rt.last_error);
        assert_eq!(
            actions,
            [LuauAction::AlertRespond(true), LuauAction::AlertRespond(false)]
        );
    }

    #[test]
    fn ink_blade_alert_handles_active_alerts_and_routes_buttons() {
        let mut rt = ink_blade_runtime();
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let theme = test_theme();
        let mut render = |active, has_cancel, x| {
            rt.render_alert(
                &surface,
                &mut fonts,
                &mut atlas,
                FrameTiming::default(),
                PointerFrame {
                    x,
                    y: 492.,
                    left_pressed: true,
                    ..Default::default()
                },
                &theme,
                &AlertModalSnapshot {
                    active,
                    has_cancel,
                    button_hashes: [1, u32::from(has_cancel), 0, 0, 0],
                    title: "Exit Game".into(),
                    body: "Exit the game?\n\nUnsaved progress will be lost.".into(),
                    confirm_label: "Confirm".into(),
                    cancel_label: "Cancel".into(),
                    ..Default::default()
                },
            )
        };
        assert_eq!(render(false, true, 820.), (false, vec![]));
        assert_eq!(
            render(true, true, 820.),
            (true, vec![LuauAction::AlertRespond(true)])
        );
        assert_eq!(
            render(true, true, 630.),
            (true, vec![LuauAction::AlertRespond(false)])
        );
        assert_eq!(render(true, false, 630.), (true, vec![]));
        assert!(rt.last_error.is_none(), "{:?}", rt.last_error);
    }

    #[test]
    fn saveload_requires_explicit_true_and_ink_blade_declines_inactive_pages() {
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let mut rt = ink_blade_runtime();
        assert!(rt.has_saveload_hook() && rt.status().has_saveload_hook);
        for body in [
            "",
            "return nil",
            "return false",
            "return 1",
            "error('failed')",
        ] {
            if !body.is_empty() {
                rt = LuauRuntime::default();
                let script = format!("function on_render_saveload(ctx) {body} end");
                rt.load_pack("test", Path::new("."), 1, Some(&script));
            }
            assert!(rt.has_saveload_hook());
            let (handled, acts) = rt.render_saveload(
                &surface,
                &mut fonts,
                &mut atlas,
                FrameTiming::default(),
                PointerFrame::default(),
                &test_theme(),
                SaveLoadSnapshot::default(),
            );
            assert!(!handled && acts.is_empty() && (!body.is_empty() || rt.last_error.is_none()));
        }
    }

    #[test]
    fn switching_to_scriptless_pack_drains_canvas_without_render_hook() {
        let mut rt = LuauRuntime::default();
        rt.load_pack("ink-blade", Path::new("."), 1, Some("return true"));
        rt.draw_state.canvas_images.lock().unwrap().insert(
            "image".into(), CachedCanvasImage { canvas_id: 42, w: 1, h: 1 },
        );
        rt.load_pack("editorial", Path::new("."), 2, None);
        assert!(rt.lua.is_none());
        let status = serde_json::to_value(rt.status()).unwrap();
        assert_eq!(status["pending_canvases"], 1);
        assert_eq!(status["has_pengvin_hook"], false);
        assert_eq!(status["has_transition_hook"], false);
        assert_eq!(*rt.draw_state.pending_destroy_canvases.lock().unwrap(), [42]);
        let surface = crate::test_support::test_overlay();
        rt.drain_canvases(&surface);
        rt.drain_canvases(&surface);
        assert_eq!(crate::test_support::CALLS.take().destroys, [42]);
        assert!(rt.draw_state.pending_destroy_canvases.lock().unwrap().is_empty());
        assert_eq!(serde_json::to_value(rt.status()).unwrap()["pending_canvases"], 0);
    }

    #[test]
    fn ink_blade_ready_without_selection_disables_both_actions() {
        let mut rt = instrumented_ink("");
        let page = SaveLoadSnapshot {
            active: true, vm_attached: true, ready: true, mode: "load", ..Default::default()
        };
        for x in [1015., 1105.] {
            let result = rt.render_saveload(
                &crate::svg_atlas::tests::test_overlay(), &mut CustomFontCache::default(),
                &mut SvgAtlasCache::default(), FrameTiming::default(),
                PointerFrame { x, y: 689., left_pressed: true, ..Default::default() },
                &test_theme(), page.clone(),
            );
            assert_eq!(result, (true, vec![]), "{:?}", rt.last_error);
            assert!(rt.last_error.is_none());
        }
    }

    #[test]
    fn ink_blade_saveload_freezes_rows_and_routes_clicks_and_scrolling() {
        use crate::fwui_hooks::SaveLoadSlotSnapshot;
        let script = concat!(
            r#"
            local viui = table.clone(viui)
            viui.draw = table.clone(viui.draw)
            local draw, seen = viui.draw.font_text, {}
            viui.draw.font_text = function(font, x, y, text, size, color, align)
                seen[text] = true
                if text == "Last line" then assert(y >= 92 and y + size <= 660) end
                draw(font, x, y, text, size, color, align)
            end
            "#,
            include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/ui.luau"),
            r#"
            local render = on_render_saveload
            function on_render_saveload(ctx)
                local page = ctx.saveload
                if not page.vm_attached then
                    seen = {}
                    assert(page.active and render(ctx))
                    assert(seen["LOADING..."] and not seen.SAVE and not seen.LOAD)
                    return true
                end
                local row = page.slots[1]
                assert(page.active and page.vm_attached and page.slot_count == #page.slots)
                assert(row.index == 1 and row.physical_slot == 15 and row.is_autosave)
                assert(row.mission_title == "Chapter" and row.title == "Hill")
                assert(row.date == "05/02" and row.time == "19:41")
                assert(not pcall(function() page.mode = "save" end))
                assert(not pcall(function() page.slots[1] = nil end))
                assert(not pcall(function() row.can_action = true end))
                viui.actions.saveload_select(0)
                viui.actions.saveload_confirm(-1)
                viui.actions.saveload_delete(1.5)
                viui.actions.saveload_confirm(2^32)
                seen = {}
                assert(render(ctx))
                assert((seen[string.upper(page.mode)] or seen[string.upper(page.mode) .. " GAME"]) and seen.Delete and seen.Back)
                if page.mode == "save" and page.slots[page.selected_index].action == "overwrite" then
                    assert(seen.OVERWRITE)
                end
                local body = save_view.layout.body
                assert(body[#body] == "Last line" and body[#body - 1] == "")
                if ctx.pointer.wheel == -12000 then
                    assert(seen["Last line"] and save_view.list == 0)
                elseif ctx.pointer.wheel == -120 then
                    assert(save_view.list > 0 and save_view.page > 0)
                end
                return true
            end
            "#
        );
        let mut rt = LuauRuntime::default();
        rt.load_pack(
            "ink-blade",
            &installed_ink_dir(),
            1,
            Some(script),
        );
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let mut page = SaveLoadSnapshot {
            active: true,
            vm_attached: true,
            ready: true,
            mode: "load",
            selected_index: 1,
            slot_count: 16,
            slots: (1..=16)
                .map(|index| SaveLoadSlotSnapshot {
                    index,
                    physical_slot: 16 - index,
                    is_autosave: index == 1,
                    title: "Hill".into(),
                    mission_title: "Chapter".into(),
                    date: "05/02".into(),
                    time: "19:41".into(),
                    description: format!("{}\nLast line", "A long paragraph.\n".repeat(40)),
                    action: "load",
                    can_delete: true,
                    can_action: true,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut click = |page: &SaveLoadSnapshot, x, y, wheel, expected: Option<LuauAction>| {
            let pointer = PointerFrame {
                x,
                y,
                wheel,
                left_pressed: true,
                ..Default::default()
            };
            let (handled, actions) = rt.render_saveload(
                &surface,
                &mut fonts,
                &mut atlas,
                FrameTiming::default(),
                pointer,
                &test_theme(),
                page.clone(),
            );
            assert!(handled, "{:?}", rt.last_error);
            assert_eq!(actions, expected.into_iter().collect::<Vec<_>>());
        };
        let loading = SaveLoadSnapshot { active: true, ..Default::default() };
        click(&loading, 0., 0., 0, None);
        click(&page, 200., 158., 0, Some(LuauAction::SaveLoadSelect(1)));
        // Load/overwrite actions open the in-panel confirm dialog first.
        // Legend at 720p: rx=1248, Esc Back (~68), gap 18.67, LOAD button (~90.67) -> center ~1105, y=689.
        click(&page, 1105., 689., 0, None);
        // Cancel button (right half of centered dialog at 1280x720) dismisses without firing.
        click(&page, 734., 413., 0, None);
        // Re-open load confirm and click Confirm button (left half of centered dialog).
        click(&page, 1105., 689., 0, None);
        click(&page, 546., 413., 0, Some(LuauAction::SaveLoadConfirm(15)));
        // Only the host asks for delete confirmation.
        click(&page, 1015., 689., 0, Some(LuauAction::SaveLoadDelete(15)));
        // The former confirm button area belongs to the underlying list again.
        click(&page, 546., 413., 0, Some(LuauAction::SaveLoadSelect(6)));
        click(&page, 900., 230., -12000, None);
        click(&page, 200., 175., -120, Some(LuauAction::SaveLoadSelect(2)));
        click(&loading, 0., 0., 0, None);
        page.mode = "save";
        page.selected_index = 16;
        page.slots[15].action = "overwrite";
        click(&page, 1105., 689., 0, None);
        click(&page, 546., 413., 0, Some(LuauAction::SaveLoadConfirm(0)));
        // Empty save slot executes immediately without a confirm dialog.
        page.slots[15].action = "save";
        click(&page, 1105., 689., 0, Some(LuauAction::SaveLoadConfirm(0)));
        // Busy runner disables actions.
        page.ready = false;
        click(&page, 1105., 689., 0, None);
        click(&page, 1015., 689., 0, None);
        page.ready = true;
        page.slots[15].can_action = false;
        page.slots[15].can_delete = false;
        click(&page, 1105., 689., 0, None);
        click(&page, 1015., 689., 0, None);
    }

    #[test]
    fn help_requires_explicit_true_to_hide_stock() {
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        for body in ["return false", "return nil", "return 1", "error('failed')"] {
            let mut rt = LuauRuntime::default();
            let script = format!("function on_render_help(ctx) {body} end");
            rt.load_pack("test", Path::new("."), 1, Some(&script));
            assert!(rt.has_help_hook());
            let (handled, _) = rt.render_help(
                &surface,
                &mut fonts,
                &mut atlas,
                FrameTiming::default(),
                PointerFrame::default(),
                &test_theme(),
                HelpSnapshot::default(),
            );
            assert!(!handled, "{body}");
        }
    }

    fn instrumented_ink(checks: &str) -> LuauRuntime {
        let mut rt = LuauRuntime::default();
        let script = format!(
            "local viui = table.clone(viui)\nviui.draw = table.clone(viui.draw)\n{}\n{checks}",
            include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/ui.luau"),
        );
        rt.load_pack(
            "ink-blade",
            &installed_ink_dir(),
            1,
            Some(&script),
        );
        assert!(rt.last_error.is_none(), "{:?}", rt.last_error);
        rt
    }

    #[test]
    fn ink_blade_game_switch_draws_cards_on_the_click_frame_and_reverses() {
        let mut rt = instrumented_ink(r#"
            local render, draw, seen = on_render_pause, viui.draw.font_text, {}
            viui.draw.font_text = function(font, x, y, text, ...)
                seen[text] = true
                return draw(font, x, y, text, ...)
            end
            function on_render_pause(ctx)
                seen = {}
                assert(render(ctx))
                if ctx.pointer.y > 600 then
                    assert(seen.Resume and pause_tab == "game")
                elseif ctx.pointer.x > 300 then
                    assert(pause_tab == "game" and seen["Save Game"] and seen["Load Game"] and seen["New Game"])
                else
                    assert(pause_tab == "command" and not seen["Load Game"])
                end
                return true
            end
        "#);
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let page = PauseViewContext {
            page: "root", replace_stock: true, custom_settings: true, replace_wheel: true,
            hud_mode: "Dynamic", hud_active: true, active_pack_id: "ink-blade",
            active_pack_name: "Ink & Blade", packs: &[], live_rows: &[], activity: None,
            game_available: [true; 3],
        };
        for (x, y, expected) in [
            (473., 45., vec![]),
            (250., 45., vec![]),
            (473., 45., vec![]),
            (1210., 689., vec![LuauAction::PauseResume]),
        ] {
            let frame = rt.render_pause(
                &surface, &mut fonts, &mut atlas, FrameTiming::default(),
                PointerFrame { x, y, left_pressed: true, ..Default::default() },
                &test_theme(), &page, &HudTelemetrySnapshot::default(),
                &RadioSnapshot::default(), &VehicleSnapshot::default(),
            );
            assert_eq!(frame, (true, expected), "{:?}", rt.last_error);
        }
    }

    #[test]
    fn ink_blade_rich_help_draws_inline_symbols_wraps_unicode_and_backs_out() {
        use crate::fwui_hooks::{HelpArticleSnapshot, HelpSectionSnapshot};
        let mut rt = instrumented_ink(r#"
            local d, render = viui.draw, on_render_help
            local draw, icon, image, rect = d.font_text, d.icon, d.image_3slice, d.rect
            local seen, icons, brushes, washes = {}, {}, 0, 0
            d.font_text = function(font, x, y, text, px, color, align)
                seen[text] = { x = x, y = y, px = px, align = align, color = color }
                return draw(font, x, y, text, px, color, align)
            end
            d.icon = function(id, ...)
                local ok = icon(id, ...)
                icons[id] = ok
                return ok
            end
            d.image_3slice = function(path, ...)
                if path == "assets/brush_row.png" then brushes += 1 end
                return image(path, ...)
            end
            d.rect = function(x, y, w, h, color, ...)
                if color[4] == 0.055 then washes += 1 end
                return rect(x, y, w, h, color, ...)
            end
            function on_render_help(ctx)
                seen, icons, brushes, washes = {}, {}, 0, 0
                assert(render(ctx))
                local layout = help_view.layout
                assert(layout.rich and layout.body[2] == "" and #layout.rich[2] == 0)
                assert(layout.body[1] == "Press this E for Fuel Unlisted now")
                assert(seen["Press this"] and seen.E.align == 1 and seen.E.y > seen["Press this"].y)
                assert(icons.fuel == true and not seen.Fuel)
                assert(icons.info == true and not seen.Unlisted and icons.icon_unlisted == nil)
                assert(seen.now.x > seen.E.x + 2 * 23)
                assert(#layout.body > 4 and table.concat(layout.body, "", 3) == string.rep("界é", 110))
                for i = 3, #layout.body do
                    assert(utf8.len(layout.body[i]) and #layout.rich[i] == 1)
                    assert(d.font_measure("sans", layout.body[i], seen.now.px) <= 412)
                end
                assert(brushes == 1 and seen.First.color == INK_DARK and seen.Second.color == INK_TEXT)
                assert(washes == (ctx.pointer.left_pressed and 0 or 1))
                return true
            end
        "#);
        let help = HelpSnapshot {
            active: true, vm_attached: true, entry_count: 2, primary_index: 0, secondary_index: 0,
            categories: vec![HelpCategorySnapshot { label: "Controls".into(), ..Default::default() }],
            sections: vec![HelpSectionSnapshot {
                articles: ["First", "Second"].into_iter().enumerate().map(|(i, label)| HelpArticleSnapshot {
                    ordinal: i as u32, label: label.into(), ..Default::default()
                }).collect(), ..Default::default()
            }],
            raw_description: format!("Press this ~KEY_E~ for ~ICON_FUEL~ ~ICON_UNLISTED~ now~n~~n~{}", "界é".repeat(110)),
            ..Default::default()
        };
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        for (x, y, left_pressed, expected) in [
            (200., 204., false, vec![]), (1210., 689., true, vec![LuauAction::HelpBack]),
        ] {
            let result = rt.render_help(
                &surface, &mut fonts, &mut atlas, FrameTiming::default(),
                PointerFrame { x, y, left_pressed, ..Default::default() },
                &test_theme(), help.clone(),
            );
            assert_eq!(result, (true, expected), "{:?}", rt.last_error);
        }
    }

    #[test]
    fn ink_blade_ui_back_dismisses_one_scripted_confirmation() {
        let mut rt = instrumented_ink("save_view.confirm = { kind = 'load', slot = 2 }");
        assert_eq!(rt.saveload_has_confirm(), Ok(true));
        assert_eq!(rt.dismiss_saveload_confirm(), Ok(true));
        assert_eq!(rt.saveload_has_confirm(), Ok(false));
        assert_eq!(rt.dismiss_saveload_confirm(), Ok(false));
        assert!(rt.draw_state.drain_actions().is_empty());
    }

    #[test]
    fn ink_blade_saveload_hover_and_back_respect_selection_and_confirmation() {
        use crate::fwui_hooks::SaveLoadSlotSnapshot;
        let mut rt = instrumented_ink(r#"
            local d, render = viui.draw, on_render_saveload
            local image, rect, text = d.image_3slice, d.rect, d.font_text
            local brushes, washes, light = 0, 0, false
            d.image_3slice = function(path, ...)
                if path == "assets/brush_row.png" then brushes += 1 end
                return image(path, ...)
            end
            d.rect = function(x, y, w, h, color, ...)
                if color[4] == 0.055 then washes += 1 end
                return rect(x, y, w, h, color, ...)
            end
            d.font_text = function(font, x, y, label, size, color, ...)
                if label == "Second" then light = color == INK_TEXT end
                return text(font, x, y, label, size, color, ...)
            end
            function on_render_saveload(ctx)
                brushes, washes, light = 0, 0, false
                assert(render(ctx))
                assert(brushes == 1 and light)
                assert(washes == (ctx.pointer.left_pressed and 0 or 1))
                if ctx.pointer.x == 1105 then assert(save_view.confirm) end
                if ctx.pointer.x == 1210 then assert(not save_view.confirm) end
                return true
            end
        "#);
        let page = SaveLoadSnapshot {
            active: true, ready: true, vm_attached: true, mode: "load", selected_index: 1, slot_count: 2,
            slots: ["First", "Second"].into_iter().enumerate().map(|(i, name)| SaveLoadSlotSnapshot {
                index: i as u32 + 1, physical_slot: i as u32, title: name.into(),
                action: "load", can_action: true, ..Default::default()
            }).collect(), ..Default::default()
        };
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        for (x, y, left_pressed, expected) in [
            (200., 158., false, vec![]), (1105., 689., true, vec![]),
            (1210., 689., true, vec![]), (1210., 689., true, vec![LuauAction::SaveLoadBack]),
        ] {
            let result = rt.render_saveload(
                &surface, &mut fonts, &mut atlas, FrameTiming::default(),
                PointerFrame { x, y, left_pressed, ..Default::default() },
                &test_theme(), page.clone(),
            );
            assert_eq!(result, (true, expected), "{:?}", rt.last_error);
        }
    }

    #[test]
    fn ink_blade_standalone_loads_all_nine_hooks_and_instant_game_tab() {
        let edited = format!("-- user tweak\n{}", include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/ui.luau"));
        let mut rt = LuauRuntime::default();
        rt.load_pack(
            "ink-blade",
            &installed_ink_dir(),
            1,
            Some(&edited),
        );
        let status = serde_json::to_value(rt.status()).unwrap();
        assert_eq!(status["has_pengvin_hook"], true);
        assert_eq!(status["has_transition_hook"], true);
        assert!(rt.has_transition_hook());
        assert!(rt.has_pause_hook());
        assert!(rt.has_game_hook());
        assert!(rt.has_settings_hook());
        assert!(rt.has_pengvin_hook());
        assert!(rt.has_help_hook());
        assert!(rt.has_saveload_hook());
        assert!(rt.has_alert_hook());
        assert!(rt.has_photo_hook());

        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let pctx = PauseViewContext {
            page: "root",
            replace_stock: true,
            custom_settings: true,
            replace_wheel: true,
            hud_mode: "Dynamic",
            hud_active: true,
            active_pack_id: "ink-blade",
            active_pack_name: "Ink & Blade (Luau)",
            packs: &[],
            live_rows: &[],
            activity: None,
            game_available: [true, true, false],
        };
        // Frame 0: click GAME tab (tab #3 of 8) -> ZERO native actions, instant local switch!
        let step = 1280.0 * 0.696 / 8.0;
        let game_x = 1280.0 * 0.152 + 2.5 * step;
        let (handled, actions) = rt.render_pause(
            &surface,
            &mut fonts,
            &mut atlas,
            FrameTiming { elapsed: 1.0, frame: 1, dt: 0.016 },
            PointerFrame { x: game_x, y: 45.0, left_pressed: true, ..Default::default() },
            &test_theme(),
            &pctx,
            &HudTelemetrySnapshot::default(),
            &RadioSnapshot::default(),
            &VehicleSnapshot::default(),
        );
        assert!(handled && actions.is_empty(), "{:?} {:?}", rt.last_error, actions);
        // Frame 1: move pointer away, GAME tab stays active; click Load Game row (row 2 -> y=192)
        let (handled, actions) = rt.render_pause(
            &surface,
            &mut fonts,
            &mut atlas,
            FrameTiming { elapsed: 1.02, frame: 2, dt: 0.016 },
            PointerFrame { x: 200.0, y: 192.0, left_pressed: true, ..Default::default() },
            &test_theme(),
            &pctx,
            &HudTelemetrySnapshot::default(),
            &RadioSnapshot::default(),
            &VehicleSnapshot::default(),
        );
        assert!(handled, "{:?}", rt.last_error);
        assert_eq!(actions, vec![LuauAction::PauseNav("load".into())]);
        // Row 3 (New Game) is disabled via game_available[2] = false
        let (handled, actions) = rt.render_pause(
            &surface,
            &mut fonts,
            &mut atlas,
            FrameTiming { elapsed: 1.04, frame: 3, dt: 0.016 },
            PointerFrame { x: 200.0, y: 240.0, left_pressed: true, ..Default::default() },
            &test_theme(),
            &pctx,
            &HudTelemetrySnapshot::default(),
            &RadioSnapshot::default(),
            &VehicleSnapshot::default(),
        );
        assert!(handled && actions.is_empty(), "{:?} {:?}", rt.last_error, actions);
    }

    #[test]
    fn ink_blade_help_selects_tabs_and_rows_and_scrolls_panes_independently() {
        use crate::fwui_hooks::{HelpArticleSnapshot, HelpSectionSnapshot};

        let mut rt = LuauRuntime::default();
        let script = concat!(
            r#"
            local viui = table.clone(viui)
            viui.draw = table.clone(viui.draw)
            local draw_text, drew_tip = viui.draw.font_text, false
            viui.draw.font_text = function(font, x, y, text, size, color, align)
                if text == "Tip: Try again" then
                    assert(y >= 92 and y + size <= 660)
                    drew_tip = true
                end
                draw_text(font, x, y, text, size, color, align)
            end
            "#,
            include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/ui.luau"),
            r#"
            local render = on_render_help
            function on_render_help(ctx)
                local h = ctx.help
                local row = h.sections[1].articles[2]
                assert(row == h.articles[2] and row.ordinal == 1 and row.id == 101)
                assert(row.section_label == "Activities" and not row.active)
                assert(not pcall(function() row.id = 0 end))
                assert(not pcall(function() h.sections[1].articles[2] = nil end))
                assert(not pcall(function() h.articles[1] = nil end))
                drew_tip = false
                assert(render(ctx))
                local body = help_view.layout.body
                assert(body[#body] == "Tip: Try again" and body[#body - 1] == "")
                if ctx.pointer.wheel == -120 then
                    assert(help_view.page > 0 and help_view.list == 0 and not drew_tip)
                elseif ctx.pointer.wheel == -12000 then
                    assert(drew_tip and help_view.list == 0)
                end
                viui.actions.help_select(-1, 0)
                viui.actions.help_select(1, 1.5)
                viui.actions.help_select(1, 2^31)
                return true
            end
            "#
        );
        rt.load_pack(
            "ink-blade",
            &installed_ink_dir(),
            1,
            Some(script),
        );
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let help = HelpSnapshot {
            active: true,
            vm_attached: true,
            primary_index: 1,
            entry_count: 30,
            title: "Controls".into(),
            description: format!(
                "{}\n{}\n\nTip: Try again",
                "A paragraph.\n".repeat(80),
                "é".repeat(250)
            ),
            categories: [1, 3]
                .map(|source_index| HelpCategorySnapshot {
                    source_index,
                    label: "Controls".into(),
                    ..Default::default()
                })
                .to_vec(),
            sections: vec![HelpSectionSnapshot {
                label: "Activities".into(),
                articles: (0..30)
                    .map(|ordinal| HelpArticleSnapshot {
                        ordinal,
                        id: ordinal + 100,
                        label: format!("Row {ordinal}"),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        // At 720p the category strip sits over the left column. The second row
        // follows the section heading and the active article.
        for (x, y, wheel, expected) in [
            (230., 70., 0, Some(LuauAction::HelpSelect(3, 0))),
            (880., 245., -120, None),
            (880., 245., -12000, None),
            (200., 234., 0, Some(LuauAction::HelpSelect(1, 1))),
            (200., 234., -1, Some(LuauAction::HelpSelect(1, 2))),
        ] {
            let pointer = PointerFrame {
                x,
                y,
                wheel,
                left_pressed: expected.is_some(),
                ..Default::default()
            };
            let (handled, actions) = rt.render_help(
                &surface,
                &mut fonts,
                &mut atlas,
                FrameTiming::default(),
                pointer,
                &test_theme(),
                help.clone(),
            );
            assert!(handled, "{:?}", rt.last_error);
            assert_eq!(actions, expected.into_iter().collect::<Vec<_>>());
        }
    }

    #[test]
    fn ink_blade_submenus_route_game_clicks_and_fall_back_without_help_data() {
        let mut rt = ink_blade_runtime();
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let mut rows = game_rows().to_vec();
        rows.push(PauseRowInfo {
            kind: PauseRowKind::Mission,
            is_mission: true,
            game_action: None,
            label: "Retry Checkpoint".into(),
            ..rows[2].clone()
        });
        let ctx = game_context(&rows);
        // Canonical shell at 720p: list_x=66.56, list_y=92, sec_hdr_h=28, row_h=48.
        for (y, index) in [(144.0, 2), (192.0, 3)] {
            let pointer = PointerFrame {
                x: 200.0,
                y,
                left_pressed: true,
                ..Default::default()
            };
            let (handled, actions) = rt.render_game(
                &surface,
                &mut fonts,
                &mut atlas,
                FrameTiming::default(),
                pointer,
                &test_theme(),
                &ctx,
                &HudTelemetrySnapshot::default(),
                &RadioSnapshot::default(),
                &VehicleSnapshot::default(),
            );
            assert!(handled, "{:?}", rt.last_error);
            assert_eq!(actions, [LuauAction::PauseRowIndex(index)]);
            assert!(rt.game_capture_zone.unwrap().contains(pointer.x, y));
        }
        let help = HelpSnapshot {
            active: true,
            ..Default::default()
        };
        let (handled, actions) = rt.render_help(
            &surface,
            &mut fonts,
            &mut atlas,
            FrameTiming::default(),
            PointerFrame::default(),
            &test_theme(),
            help,
        );
        assert!(!handled && actions.is_empty());
        assert!(rt.last_error.is_none(), "{:?}", rt.last_error);
        let photo = PhotoTelemetrySnapshot {
            active: true,
            clock: 10,
            last_active_stamp: 9,
            activity_delta: 1,
            take_status_fallback: -1,
            filter: crate::fwui_hooks::build_photo_filter_snapshot([0.; 8], [1.; 8], 0.5, 1, 80, 8),
            ..PhotoTelemetrySnapshot::default()
        };
        let (handled, actions) = rt.render_photo(
            &surface,
            &mut fonts,
            &mut atlas,
            FrameTiming::default(),
            PointerFrame::default(),
            &test_theme(),
            photo,
        );
        assert!(handled && actions.is_empty());
        assert!(rt.last_error.is_none(), "{:?}", rt.last_error);
    }

    #[test]
    fn photo_requires_explicit_true_to_hide_stock() {
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        let mut rt = LuauRuntime::default();
        for (generation, body, expected) in [(1, "return true", true), (2, "", false),
            (3, "return false", false), (4, "return 1", false)]
        {
            let script = format!(r#"
                function on_render_photo(ctx)
                    assert(ctx.photo.active and ctx.photo.selected_row == nil)
                    viui.actions.set_photo_capture_zone(20, 20, 350, 680)
                    {body}
                end
            "#);
            rt.load_pack("photo-test", Path::new("."), generation, Some(&script));
            let (handled, acts) = rt.render_photo(
                &surface, &mut fonts, &mut atlas, FrameTiming::default(), PointerFrame::default(),
                &test_theme(), PhotoTelemetrySnapshot { active: true, ..Default::default() },
            );
            assert_eq!(handled, expected);
            assert_eq!(rt.photo_capture_zone, expected.then_some([20., 20., 350., 680.]));
            assert!(acts.is_empty() && rt.last_error.is_none(), "{:?}", rt.last_error);
        }
    }

    #[test]
    fn ink_blade_photo_studio_renders_tabs_rows_and_routes_actions() {
        use crate::fwui_hooks::{PhotoPromptSnapshot, PhotoRowSnapshot};

        let mut rt = ink_blade_runtime();
        let lua = rt.lua.as_ref().unwrap();
        lua.load(r#"
            local render, font_text, rect = on_render_photo, viui.draw.font_text, viui.draw.rect
            function on_render_photo(ctx)
                local text, rects = {}, 0
                viui.draw.font_text = function(font, x, y, label, ...)
                    text[label] = true
                    font_text(font, x, y, label, ...)
                end
                viui.draw.rect = function(...)
                    rects += 1
                    rect(...)
                end
                local handled = render(ctx)
                viui.draw.font_text, viui.draw.rect = font_text, rect
                if ctx.photo.ui_hidden then
                    assert(next(text) == nil and rects == 0)
                else
                    assert(text["PHOTO STUDIO"] and text.Camera and text.Lighting and text.Overlays)
                    assert(text.Exposure and text.Grid and text.OFF and text["DELETE LIGHT"])
                    assert(text["Photo saved"] and text["MOVE [WASD]"])
                    assert(ctx.photo.selected_row == 0 and ctx.photo.rows[2].index == 1)
                    assert(not pcall(function() ctx.photo.rows[2].disabled = true end))
                end
                return handled
            end
        "#).set_mode(mlua::ChunkMode::Text).exec().unwrap();
        let page = PhotoTelemetrySnapshot {
            active: true,
            tab_title: "Camera".into(),
            selected_row: 0,
            rows: vec![
                PhotoRowSnapshot { label: "Exposure".into(), value: "0.0".into(),
                    kind: "slider", selected: true, has_meter: true, meter_frac: 0.5,
                    meter_start_frac: 0.5, ..Default::default() },
                PhotoRowSnapshot { index: 1, label: "Grid".into(), value: "Off".into(),
                    kind: "toggle", ..Default::default() },
                PhotoRowSnapshot { index: 2, label: "Locked".into(), kind: "slot",
                    disabled: true, ..Default::default() },
            ],
            toast_visible: true,
            toast_text: "Photo saved".into(),
            prompts: vec![
                PhotoPromptSnapshot { label: "Move".into(), key: "WASD".into(), ..Default::default() },
                PhotoPromptSnapshot { label: "Delete Light".into(), key: "F".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut atlas = SvgAtlasCache::default();
        for (x, y, hidden, expected) in [
            (130., 83., false, Some(LuauAction::PhotoSelectTab(1))),
            (85., 187., false, Some(LuauAction::PhotoSelectRow(1))),
            (350., 135., false, Some(LuauAction::PhotoStep { row: 0, delta: 1 })),
            (330., 190., false, Some(LuauAction::PhotoStep { row: 1, delta: 1 })),
            (330., 242., false, None),
            (154., 670., false, Some(LuauAction::PhotoAction("restore".into()))),
            (330., 190., true, None),
        ] {
            let (handled, actions) = rt.render_photo(
                &surface, &mut fonts, &mut atlas, FrameTiming::default(),
                PointerFrame { x, y, left_pressed: true, ..Default::default() }, &test_theme(),
                PhotoTelemetrySnapshot { ui_hidden: hidden, ..page.clone() },
            );
            assert!(handled, "{:?}", rt.last_error);
            assert_eq!(actions, expected.into_iter().collect::<Vec<_>>(), "at ({x}, {y})");
            assert_eq!(rt.photo_capture_zone, (!hidden).then_some([20., 20., 364., 680.]));
        }
        let step = Some(LuauAction::PhotoStep { row: 0, delta: 1 });
        for (x, y, press, down, dt, expected, drag) in [
            (198.5, 152., true, true, 0., Some(LuauAction::PhotoSetFrac { row: 0, frac: 0.5 }), true),
            (900., 400., false, true, 0., Some(LuauAction::PhotoSetFrac { row: 0, frac: 1. }), true),
            (900., 400., false, false, 0., None, false),
            (350., 135., true, true, 0., step.clone(), false),
            (350., 135., false, true, 0.30, None, false),
            (350., 135., false, true, 0.021, step.clone(), false),
            (350., 135., false, true, 0.055, step, false),
            (350., 135., false, false, 0.1, None, false),
        ] {
            let (handled, actions) = rt.render_photo(
                &surface, &mut fonts, &mut atlas, FrameTiming { dt, ..Default::default() },
                PointerFrame { x, y, left_pressed: press, left_down: down, left_released: !down, ..Default::default() },
                &test_theme(), page.clone(),
            );
            assert!(handled, "{:?}", rt.last_error);
            assert_eq!(actions, expected.into_iter().collect::<Vec<_>>());
            assert_eq!(rt.photo_capture_zone, Some(if drag { [0., 0., 1280., 720.] } else { [20., 20., 364., 680.] }));
        }
    }

    #[test]
    fn survival_cross_script_loads_and_configures_realtime_wheel_fx() {
        let mut rt = LuauRuntime::default();
        rt.load_pack(
            "survival-cross",
            Path::new("/tmp"),
            1,
            Some(include_str!("../../../addons/viui-pack-survival-cross/packs/survival-cross/ui.luau")),
        );
        assert!(rt.last_error.is_none(), "err={:?}", rt.last_error);
        assert!(rt.has_wheel_hook());
        assert!(rt.has_hud_hook());
        let fx = rt.wheel_fx();
        assert_eq!(fx.time_scale, Some(1.0));
        assert_eq!(fx.blur, Some(false));
        assert!(fx.free_cursor);
    }
}
