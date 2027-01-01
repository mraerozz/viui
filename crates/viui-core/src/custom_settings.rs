//! 100% custom GPU-rendered Settings menu bound directly to `SettingsVM`.
//!
//! Reads tabs, sections, and item headers on the script `tick()` thread only (never detours
//! `0x239D470`), renders a clean 3-zone layout (top bar, left category rail, scrollable
//! section list, right description inspector), and dispatches mutations safely back on `tick()`.

#![allow(unsafe_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

mod session;
mod text;
pub(crate) use session::{MutationQueue, RevertStep};
use session::{Projection, RowId, Session, Value};
pub(crate) use text::TextRequest;
use text::{Repeat, TextState};

use crate::host::title::Memory;
use crate::host::draw::Overlay;

use crate::fwui_hooks::{
    ConverterInput, format_via_ui_converter, is_canonical_ptr, lookup_ui_converter, resolve_localized_text,
    settings_tab_count,
};
use crate::input::PointerFrame;
use crate::luau_runtime::MenuKeys;
use crate::render::{CustomFontCache, Rect, draw_button};
use crate::theme::{PackManager, ResolvedTheme};
use crate::ui_kit::{
    BONE, EditorialGrid, LeftRail, RailState, Scrim, body, body_scale, disabled, display, draw_directional_scrim,
    draw_editorial_slider, draw_footer_legend, draw_hairline, draw_setting_row, draw_shortcut, draw_toggle,
    draw_wayfinding_bar, wash,
};

// Verified build 1.0.2.1 `SettingsVM` offsets (cross-checked against PengVIn's `pengvin_menu`).
const VM_TABS_PTR_ARR_OFF: usize = 0xEF8;
const VM_TAB_ID_OFF: usize = 0x30;
const VM_ITEMS_OFF: usize = 0x1008;
const VM_ACTIVE_TAB_IDX_OFF: usize = 0x1B6C;

const ITEMS_SEC_COUNT_OFF: usize = 0x21C;
const ITEMS_SEC_ARR_OFF: usize = 0x220;
const SECTION_VEC_STRIDE: usize = 0x20;
const SEC_ITEM_COUNT_OFF: usize = 0x04;
const SEC_ITEMS_PTR_OFF: usize = 0x08;
const SEC_TITLE_HASH_OFF: usize = 0x10;

// `PengItemHeader` field offsets.
const ITEM_TITLE_HASH_OFF: usize = 0x1C;
const ITEM_DESC_HASH_OFF: usize = 0x20;
const ITEM_DISABLED_HASH_OFF: usize = 0x28;
// ABI verified pengvin_menu/page/item.rs:107: PengItemHeader.action_hash at +0x2c.
const ITEM_ACTION_HASH_OFF: usize = 0x2C;
// ABI verified 0x14230bb90: TriggerFlowAction(&action_hash, 0, 0x48).
const FN_TRIGGER_FLOW_ACTION_RVA: usize = 0x0230_BB90;
const ITEM_TEMPLATE_HASH_OFF: usize = 0x34;
const ITEM_STATE_OFF: usize = 0x38;
const ITEM_FORMAT_HASH_OFF: usize = 0x58;
const ITEM_ALT_FORMAT_HASH_OFF: usize = 0x5C;
const ITEM_VT60_OFF: usize = 0x60;
const ITEM_VALUE_OFF: usize = 0x68;
const ITEM_MIN_OFF: usize = 0x6C;
const ITEM_MAX_OFF: usize = 0x70;
const ITEM_STEP_OFF: usize = 0x74;
// ABI verified 0x1423a42c6..0x1423a4318: 64-bit integer setting fields at +0x68/+0x70/+0x78.
const ITEM_MIN64_OFF: usize = 0x70;
const ITEM_MAX64_OFF: usize = 0x78;

// Verified template & format hashes (.rdata:0x06307340 & 0x1423a4f8e..0x1423a5083).
pub const TPL_DEFAULT: u32 = 0x3C5F_E332;
pub const TPL_BOOL: u32 = 0x21FD_55A2;
pub const TPL_FLOAT: u32 = 0x80F3_187A;
pub const TPL_INT_A: u32 = 0xE870_16BD;
// ABI verified 0x1423a5056: parMember type 0x0C (enum) template hash.
pub const TPL_INT_B: u32 = 0xB45C_2D5A;
// ABI verified 0x1423a4fe3: template hash slot 3.
pub const TPL_ALT_3: u32 = 0x88C2_D3C8;
// ABI verified 0x1423a5003: template hash slot 5.
pub const TPL_ALT_5: u32 = 0x7EA6_75D2;
// ABI verified 0x1423a500a: bool-formatted template alias.
pub const TPL_BOOL_ALT: u32 = 0xC7E0_FF9D;
pub const TPL_ALT_9: u32 = 0x3A2E_ED8B;
pub const TPL_HASH_ENUM: u32 = 0xCFC5_4AD4;
pub const TPL_ACTION: u32 = 0x19DC_391B;
// ABI verified 0x1423a4fed: Control Scheme template hash.
pub const TPL_CTRL_SCHEME: u32 = 0xC592_E4CA;
// ABI verified 0x14239fc00: Controls Preview category template hash.
pub const TPL_CTRL_PREVIEW: u32 = 0x9933_7444;
// ABI verified 0x1423a500d & 0x1423a5067: On/Off boolean format hash.
pub const FMT_BOOL_ON_OFF: u32 = 0x471B_54F1;
// ABI verified 0x1423a3910: 1-byte u8/bool setting observer on_changed RVA (mov al, [rcx+0x8]).
const FN_ON_CHANGED_U8_RVA: usize = 0x023A_3910;
// ABI verified 0x1423a3fe0: 8-byte i64/u64 setting observer on_changed RVA (mov rax, [rcx+0x8]).
const FN_ON_CHANGED_I64_RVA: usize = 0x023A_3FE0;
// ABI verified 0x1423a4690: 64-bit integer setting observer on_changed RVA.
const FN_ON_CHANGED_U64_RVA: usize = 0x023A_4690;
// ABI verified 0x1423a70b0: (SettingsVM*) -> void, restores only the native focused row.
const FN_SETTINGS_RESTORE_FOCUSED_RVA: usize = 0x023A_70B0;

// ABI verified 0x1423a70fd: signed visible row index at SettingsVM + 0x1b70.
const VM_FOCUSED_INDEX: usize = 0x1B70;
// ABI verified 0x14239c580: (items*, i32, item**, section**, position*) -> bool.
const FN_RESOLVE_VISIBLE_ROW: usize = 0x0239_C580;
// ABI verified 0x1423a714c: native default descriptor pointer on supported settings.
const ITEM_DESCRIPTOR: usize = 0x40;

const PENGVIN_TAB_MASK: u32 = 0xFFFF_0000;
const PENGVIN_TAB_TAG: u32 = 0x5056_0000;

#[derive(Clone, Debug, Default)]
pub struct SettingsTabInfo {
    pub index: usize,
    pub id: u32,
    pub title_key: u32,
    pub secondary_key: u32,
    pub layout_key: u32,
    pub selected: bool,
    pub label: String,
}

// Verified SettingsVM tab IDs (+0x30) to human-readable labels; never show raw hex in UI.
fn fallback_settings_tab_label(tab_id: u32, index: usize, is_pengvin: bool) -> String {
    if is_pengvin || (tab_id & PENGVIN_TAB_MASK) == PENGVIN_TAB_TAG {
        const PENGVIN_LABELS: [&str; 6] = ["General", "Display", "Graphics", "Input", "Overlays", "Mods"];
        if let Some(&label) = PENGVIN_LABELS.get(index) {
            return label.to_owned();
        }
    }
    let label = match tab_id {
        0x1b24_3adf => Some("Controls"),
        0x8555_6c49 => Some("Controller"),
        0xbd09_c566 => Some("Gameplay"),
        0x8cb1_18f1 => Some("Display"),
        0xe1fa_e40b => Some("UI"),
        0xb2a8_1841 => Some("Camera"),
        0xb866_13ff => Some("Audio"),
        0x5926_d505 => Some("Accessibility"),
        _ => None,
    };
    label.map(str::to_owned).unwrap_or_else(|| format!("Tab {}", index + 1))
}

impl SettingsTabInfo {
    // ABI verified 0x1423a5830: four consecutive u32 keys at +30..+3c and selected byte +40.
    fn decode(index: usize, bytes: &[u8; 17]) -> Self {
        let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let title_key = word(4);
        Self {
            index,
            id: word(0),
            title_key,
            secondary_key: word(8),
            layout_key: word(12),
            selected: bytes[16] != 0,
            label: String::new(),
        }
    }

    fn localize(&mut self, is_pengvin: bool, mut resolve: impl FnMut(u32) -> Option<String>) {
        let clean = |opt: Option<String>| {
            opt.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty() && !s.starts_with("0x") && !s.starts_with("0X"))
        };
        self.label = clean(resolve(self.title_key))
            .or_else(|| (self.secondary_key != 0).then(|| clean(resolve(self.secondary_key))).flatten())
            .unwrap_or_else(|| fallback_settings_tab_label(self.id, self.index, is_pengvin));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingValueKind {
    Bool(bool),
    Float { val: f32, min: f32, max: f32, step: f32 },
    IntSlider { val: i128, min: i128, max: i128, step: i128 },
    Int { val: i128, min: i128, max: i128, step: i128 },
    HashEnum { label: String, idx: i32, max: i32 },
    Action,
    Preview,
    Unknown(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NativeRow {
    section: u32,
    title: u32,
    unsigned: bool,
    reset_focused: bool,
}

#[derive(Clone, Debug)]
pub struct SettingItemInfo {
    pub(crate) native: NativeRow,
    pub ptr: usize,
    pub action_hash: u32,
    pub template_hash: u32,
    pub format_hash: u32,
    pub alt_format_hash: u32,
    pub converter_vt_rva: usize,
    pub state: u8,
    pub disabled: bool,
    pub disabled_reason: String,
    pub is_64bit: bool,
    pub is_u8: bool,
    pub raw_fields: [u32; 5],
    pub title: String,
    pub desc: String,
    pub display_value: String,
    pub live_value: String,
    pub options: Vec<String>,
    pub option_count: usize,
    pub selected_option: usize,
    pub kind: SettingValueKind,
}

#[derive(Clone, Debug)]
pub struct SettingsSectionInfo {
    pub title: String,
    pub items: Vec<SettingItemInfo>,
}

#[derive(Clone, Debug, Default)]
pub struct SettingsSnapshot {
    pub vm_ptr: usize,
    pub active_tab: usize,
    pub is_pengvin: bool,
    pub tabs: Vec<SettingsTabInfo>,
    pub sections: Vec<SettingsSectionInfo>,
}

impl SettingsSnapshot {
    pub fn total_items(&self) -> usize {
        self.sections.iter().map(|s| s.items.len()).sum()
    }

    /// 0-frame optimistic tab highlight on click; reconciled from native `SettingsVM` on the next tick.
    pub fn optimistic_select_tab(&mut self, tab_idx: usize) {
        if tab_idx < self.tabs.len() {
            self.active_tab = tab_idx;
            for (i, tab) in self.tabs.iter_mut().enumerate() {
                tab.selected = i == tab_idx;
            }
        }
    }

    /// 0-frame optimistic control update on click; reconciled from native `SettingsVM` on the next tick.
    pub fn optimistic_apply(&mut self, mutation: SettingsMutation) {
        let target_ptr = match mutation {
            SettingsMutation::SetBool { ptr, .. }
            | SettingsMutation::SetFloat { ptr, .. }
            | SettingsMutation::SetU8 { ptr, .. }
            | SettingsMutation::SetInt { ptr, .. }
            | SettingsMutation::SetInt64 { ptr, .. }
            | SettingsMutation::SetHashEnumIndex { ptr, .. } => ptr,
            _ => return,
        };
        for sec in &mut self.sections {
            for item in &mut sec.items {
                if item.ptr != target_ptr {
                    continue;
                }
                item.live_value.clear();
                match (mutation, &mut item.kind) {
                    (SettingsMutation::SetBool { value, .. }, SettingValueKind::Bool(cur)) => {
                        *cur = value;
                        item.display_value = if value { "On" } else { "Off" }.to_owned();
                        item.selected_option = usize::from(value);
                    }
                    (SettingsMutation::SetFloat { value, .. }, SettingValueKind::Float { val, min, max, .. }) => {
                        *val = value.clamp(*min, max.max(*min));
                        item.display_value = format!("{:.2}", *val);
                    }
                    (
                        SettingsMutation::SetU8 { value, .. },
                        SettingValueKind::Int { val, min, max, .. } | SettingValueKind::IntSlider { val, min, max, .. },
                    ) => {
                        *val = i128::from(value).clamp(*min, (*max).max(*min));
                        item.display_value = val.to_string();
                    }
                    (
                        SettingsMutation::SetInt { value, .. },
                        SettingValueKind::Int { val, min, max, .. } | SettingValueKind::IntSlider { val, min, max, .. },
                    ) => {
                        *val = i128::from(value).clamp(*min, (*max).max(*min));
                        item.display_value = val.to_string();
                    }
                    (
                        SettingsMutation::SetInt64 { value, .. },
                        SettingValueKind::Int { val, min, max, .. } | SettingValueKind::IntSlider { val, min, max, .. },
                    ) => {
                        let clamped =
                            decode_wide(value.to_le_bytes(), item.native.unsigned).clamp(*min, (*max).max(*min));
                        *val = clamped;
                        item.display_value = clamped.to_string();
                    }
                    (
                        SettingsMutation::SetHashEnumIndex { idx, .. },
                        SettingValueKind::HashEnum { label, idx: cur, max },
                    ) => {
                        let next = idx.clamp(0, (*max).max(0));
                        *cur = next;
                        item.selected_option = next as usize;
                        if let Some(opt) = item.options.get(next as usize) {
                            *label = opt.clone();
                            item.display_value = opt.clone();
                        }
                    }
                    _ => {}
                }
                return;
            }
        }
    }
}

/// Safe mutation request queued from `overlay()` and applied on the script `tick()` thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SettingsMutation {
    SetBool { ptr: usize, value: bool },
    SetFloat { ptr: usize, value: f32 },
    SetU8 { ptr: usize, value: u8 },
    SetInt { ptr: usize, value: i32 },
    SetInt64 { ptr: usize, value: i64 },
    SetHashEnumIndex { ptr: usize, idx: i32 },
    TriggerAction { ptr: usize },
    TriggerPengvinAction { action_hash: u32 },
    RestoreFocused { vm_ptr: usize, ptr: usize },
}

#[derive(Clone, Debug, Default)]
pub struct CustomSettingsOutput {
    pub select_tab: Option<usize>,
    pub toggle_custom_mode: bool,
    pub pack_changed: bool,
    pub mutation: Option<SettingsMutation>,
    pub(crate) text: Option<TextRequest>,
}

pub(crate) fn tab_step(vk: u8, pengvin: bool, cur: usize, n: usize) -> Option<usize> {
    use crate::host::input::{VK_E, VK_Q};
    if n == 0 || (pengvin && matches!(vk, 0x5A | 0x43)) {
        return None;
    }
    match vk {
        VK_Q | 0x5A => Some((cur + n - 1) % n),
        VK_E | 0x43 => Some((cur + 1) % n),
        _ => None,
    }
}

fn keyboard_row(
    view: &Projection<'_>,
    keys: MenuKeys,
    selected: usize,
    remote: Option<RowId>,
    scroll: &mut f32,
    viewport: f32,
    reveal: bool,
) -> (Option<usize>, bool) {
    let current = view.rows.iter().position(|row| {
        row.navigable
            && match row.item {
                Some(item) => remote.is_none() && item.ptr == selected,
                None => remote == Some(row.id),
            }
    });
    let index = view.navigate(current, keys);
    if let Some(i) = index
        && reveal
    {
        *scroll = view.reveal(i, *scroll, viewport);
    }
    (index, current.is_none())
}

fn step_item(item: &SettingItemInfo, keys: MenuKeys, pengvin: bool) -> Option<SettingsMutation> {
    use SettingValueKind::*;
    if !editable(item) || !(keys.enter || keys.left || keys.right) {
        return None;
    }
    if matches!(item.kind, Action) && keys.enter {
        return if pengvin {
            crate::custom_pengvin::action_mutation_for_item(item)
        } else {
            Some(SettingsMutation::TriggerAction { ptr: item.ptr })
        };
    }
    adjust(item, if keys.left { -1 } else { 1 })
}

fn adjust(item: &SettingItemInfo, dir: i32) -> Option<SettingsMutation> {
    use SettingValueKind::*;
    match item.kind {
        Bool(on) => Value::Bool(!on).mutation(item),
        Float { val, step, .. } => text::snap_float(item, f64::from(val) + f64::from(dir) * f64::from(step)),
        Int { val, min, max, step } | IntSlider { val, min, max, step } if min < max && step > 0 => {
            Value::Int((val + i128::from(dir) * step).clamp(min, max)).mutation(item)
        }
        HashEnum { idx, max, .. } if max > 0 => {
            Value::Enum((i64::from(idx) + i64::from(dir)).rem_euclid(i64::from(max) + 1) as i32).mutation(item)
        }
        _ => None,
    }
}

#[derive(Default)]
struct ListDiagnostics {
    rect: Option<[f32; 4]>,
    viewport: f32,
    max_scroll: f32,
    interactive: bool,
}

pub struct CustomSettingsMenu {
    tab: Option<usize>,
    pub enabled: bool,
    pub snapshot: SettingsSnapshot,
    scroll_units: f32,
    list_diagnostics: ListDiagnostics,
    rail_start: usize,
    chip_start: usize,
    thumb_grab: Option<f32>,
    inspect_hover: bool,
    inspector_ptr: usize,
    inspector_scroll: f32,
    selected_item_ptr: usize,
    selected_id: Option<RowId>,
    remote: Option<RowId>,
    reveal: bool,
    dragging_ptr: Option<usize>,
    last_drag: Option<SettingsMutation>,
    text: TextState,
    session: Session,
    repeat: Repeat,
    held: (bool, bool),
    shift: bool,
}

impl Default for CustomSettingsMenu {
    fn default() -> Self {
        Self {
            tab: None,
            enabled: true,
            snapshot: SettingsSnapshot::default(),
            scroll_units: 0.,
            list_diagnostics: ListDiagnostics::default(),
            rail_start: 0,
            chip_start: 0,
            thumb_grab: None,
            inspect_hover: false,
            inspector_ptr: 0,
            inspector_scroll: 0.,
            selected_item_ptr: 0,
            selected_id: None,
            remote: None,
            reveal: false,
            dragging_ptr: None,
            last_drag: None,
            text: TextState::default(),
            session: Session::default(),
            repeat: Repeat::default(),
            held: (false, false),
            shift: false,
        }
    }
}

impl CustomSettingsMenu {
    pub fn clear_snapshot(&mut self) {
        self.cancel_interaction();
        self.inspector_ptr = 0;
        self.selected_item_ptr = 0;
        self.snapshot = SettingsSnapshot::default();
    }

    pub(crate) fn end_session(&mut self) {
        *self = Self { enabled: self.enabled, ..Self::default() };
    }

    pub(crate) fn clear_list_diagnostics(&mut self) {
        self.list_diagnostics = ListDiagnostics::default();
    }

    pub(crate) fn cancel_interaction(&mut self) {
        self.clear_list_diagnostics();
        self.reveal |= self.text.active();
        self.thumb_grab = None;
        self.dragging_ptr = None;
        self.last_drag = None;
        self.text = TextState::default();
        self.repeat = Repeat::default();
        self.remote = None;
    }

    pub(crate) fn refresh(&mut self, snap: SettingsSnapshot, page: u64) {
        if self.session.changed_owner(&snap, page) {
            self.end_session();
        }
        self.session.observe(&snap, page);
        if !self.text.valid(&snap) {
            self.cancel_interaction();
        }
        if let Some(ptr) = self.session.arrival(&snap) {
            self.selected_item_ptr = ptr;
            self.selected_id = snap.items().find(|r| r.ptr == ptr).map(|r| snap.id(r));
            self.reveal = true;
        } else if let Some(id) = self.selected_id {
            let item =
                snap.items().find(|i| i.ptr == self.selected_item_ptr && snap.id(i) == id).or_else(|| snap.unique(id));
            self.selected_item_ptr = item.map_or(0, |i| i.ptr);
            if self.dragging_ptr.is_some() && self.dragging_ptr != Some(self.selected_item_ptr) {
                self.dragging_ptr = None;
            }
        }
        self.snapshot = snap;
    }

    pub(crate) fn revert_step(&mut self) -> Option<RevertStep> {
        self.session.next(&self.snapshot)
    }
    pub(crate) fn stop_revert(&mut self) {
        self.session.stop();
    }
    pub(crate) fn text_active(&self) -> bool {
        self.text.active()
    }

    pub(crate) fn diagnostics(&self, window_focused: bool) -> serde_json::Value {
        let view = Projection::new(&self.snapshot, &self.session, self.text.query());
        serde_json::json!({
            "scroll_units": self.scroll_units,
            "max_scroll": self.list_diagnostics.max_scroll,
            "viewport": self.list_diagnostics.viewport,
            "list_rect": self.list_diagnostics.rect,
            "interactive": self.list_diagnostics.interactive && window_focused,
            "window_focused": window_focused,
            "dragging": self.dragging_ptr.is_some() || self.thumb_grab.is_some(),
            "text_active": self.text.active(),
            "numeric_edit": self.text.numeric(),
            "visible_rows": view.rows.len(),
            "visited_tabs": self.session.coverage(),
            "changed": self.session.count(),
            "reverting": self.session.running(),
            "selection": view.rows.iter().find(|r| r.item.is_some_and(|i| i.ptr == self.selected_item_ptr))
                .map(|r| r.title),
            "can_restore_focused": self.snapshot.restore_focused(Some(self.selected_item_ptr)).is_some(),
            "mods_back": crate::custom_pengvin::mods_back(&self.snapshot).is_some(),
        })
    }
    pub(crate) fn begin_text(&mut self, request: TextRequest) -> bool {
        self.repeat = Repeat::default();
        self.dragging_ptr = None;
        self.text.begin(request, &self.snapshot)
    }
    pub(crate) fn typed(&mut self, chars: &str) {
        self.text.typed(chars);
    }
    pub(crate) fn text_key(&mut self, vk: u8, modifiers: u8, edge: bool) -> Option<SettingsMutation> {
        let mutation = self.text.key(&self.snapshot, vk, modifiers, edge);
        self.reveal |= !self.text.active();
        mutation
    }
    pub(crate) fn traverse(&mut self, modifiers: u8) {
        self.text.traverse(modifiers);
    }
    pub(crate) fn modifiers(&mut self, left: bool, right: bool, shift: bool) {
        self.held = (left, right);
        self.shift = shift;
    }

    pub fn stock_pill_rect(screen_w: f32) -> Rect {
        Rect::new(screen_w.max(640.) - 148., 10., 134., 28.)
    }

    pub fn render_stock_pill(
        &mut self,
        surface: &Overlay,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        interactive: bool,
    ) -> CustomSettingsOutput {
        let r = Self::stock_pill_rect(surface.width);
        let hover = interactive && r.contains(pointer.x, pointer.y);
        let label = if self.snapshot.is_pengvin { "VIUI PengVIn" } else { "VIUI Settings" };
        draw_button(surface, r, label, true, hover, true, theme);
        CustomSettingsOutput { toggle_custom_mode: pointer.left_pressed && hover, ..Default::default() }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_and_interact(
        &mut self,
        mut keys: MenuKeys,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        packs: &mut PackManager,
        theme: &ResolvedTheme,
        interactive: bool,
    ) -> CustomSettingsOutput {
        let mut out = CustomSettingsOutput::default();
        let SettingsLayout { grid, rail, list, inspector, stock, cycle } =
            SettingsLayout::new(surface.width, surface.height);
        let s = grid.scale;
        let snap = &self.snapshot;
        let tab_changed = self.tab != Some(snap.active_tab);
        if tab_changed {
            self.tab = Some(snap.active_tab);
            self.scroll_units = 0.;
            self.chip_start = 0;
            self.inspect_hover = false;
            self.inspector_ptr = 0;
            self.inspector_scroll = 0.;
            self.remote = None;
        }
        if !interactive || (!pointer.left_down && !pointer.left_released) {
            self.thumb_grab = None;
            self.dragging_ptr = None;
            self.last_drag = None;
        }
        let over = |r: Rect| interactive && r.contains(pointer.x, pointer.y);
        let click = |r: Rect| over(r) && pointer.left_pressed;
        let browsing = interactive && !self.text.numeric();
        draw_directional_scrim(surface, theme, Scrim::Settings);
        let title = Rect::new(rail.bounds.x, stock.y - 6. * s, rail.bounds.w, stock.h + 12. * s);
        display(
            surface,
            fonts,
            title,
            if snap.is_pengvin { "PengVIn" } else { "SETTINGS" },
            42. * s,
            theme.text_primary,
            0,
        );
        let manifest = &packs.active_pack().manifest;
        let mut pack = format!("Pack: {}", manifest.name);
        if manifest.id == "editorial" && surface.measure(&pack, body_scale(surface, 13. * s)).0 > cycle.w {
            pack = "Pack: Editorial".into();
        }
        for (r, label) in [(cycle, pack.as_str()), (stock, "Stock UI")] {
            if over(r) {
                draw_wayfinding_bar(surface, r, wash(theme));
            }
            body(surface, r, label, 13. * s, if over(r) { theme.text_primary } else { theme.text_muted }, 1);
            if click(r) {
                if r == stock {
                    out.toggle_custom_mode = true;
                } else {
                    out.pack_changed = packs.select_next_pack();
                }
            }
        }

        let visible = (inspector.h / rail.pitch()).floor().max(1.) as usize;
        if tab_changed {
            self.rail_start = (snap.active_tab + 1).saturating_sub(visible);
        }
        if browsing && over(Rect { h: inspector.h, ..rail.bounds }) {
            self.rail_start = self.rail_start.saturating_add_signed(-(pointer.wheel as isize));
        }
        self.rail_start = self.rail_start.min(snap.tabs.len().saturating_sub(visible));
        for (i, tab) in snap.tabs.iter().skip(self.rail_start).take(visible).enumerate() {
            let r = rail.row(i);
            let hover = browsing && over(r) && self.dragging_ptr.is_none() && self.thumb_grab.is_none();
            let current = tab.index == snap.active_tab;
            rail.draw(surface, fonts, theme, r, &tab.label, category_state(current, hover), false);
            if !current && hover && pointer.left_pressed {
                out.select_tab = Some(tab.index);
            }
        }

        let view = Projection::new(snap, &self.session, self.text.query());
        let search = Rect::new(list.x, stock.y, cycle.x - list.x - 12. * s, stock.h);
        let clear = Rect::new(search.x + search.w - 32. * s, search.y, 32. * s, search.h);
        let searching = self.text.active() && !self.text.numeric();
        let search_c = if searching || over(search) { theme.text_primary } else { theme.text_muted };
        let field = Rect { w: search.w - 78. * s, ..search };
        let query = self.text.field();
        body(surface, field, caret_window(surface, field, &query, 15. * s), 15. * s, search_c, 0);
        if self.text.active() {
            if !self.text.query().is_empty() {
                body(
                    surface,
                    Rect::new(clear.x - 44. * s, clear.y, 44. * s, clear.h),
                    &view.rows.len().to_string(),
                    13. * s,
                    theme.accent,
                    2,
                );
            }
            body(surface, clear, "×", 19. * s, if over(clear) { theme.accent } else { search_c }, 1);
        } else {
            draw_shortcut(
                surface,
                Rect::new(field.x + field.w, field.y, 78. * s, field.h),
                s,
                theme,
                ("Ctrl", "F", ""),
            );
        }
        surface.rect(search.x, search.y + search.h, search.w, s, search_c.to_array(), 0.);
        if browsing && click(search) {
            out.text = Some(if searching && over(clear) { TextRequest::Close } else { TextRequest::Search });
        }

        if self.text.active() {
            keys = MenuKeys::default();
        }
        let local = std::mem::take(&mut self.text.keys);
        keys.up |= local.up;
        keys.down |= local.down;
        keys.enter |= local.enter;
        if !browsing {
            keys = MenuKeys::default();
        }
        let filter_changed = std::mem::take(&mut self.text.changed);
        if filter_changed {
            self.scroll_units = 0.;
            self.chip_start = 0;
            self.remote = None;
            self.inspect_hover = false;
        }
        let viewport = list.h / s;
        let max_scroll = (view.height - viewport).max(0.);
        self.list_diagnostics = ListDiagnostics {
            rect: Some([list.x, list.y, list.w, list.h]),
            viewport,
            max_scroll,
            interactive,
        };
        let over_list = browsing && self.thumb_grab.is_none() && over(list);
        let mut destination = None;
        if browsing
            && !self.text.active()
            && !view.rows.iter().any(|r| {
                r.item.is_some_and(|item| {
                    item.ptr == self.selected_item_ptr && matches!(item.kind, SettingValueKind::Bool(_))
                })
            })
        {
            self.repeat.sample(self.selected_item_ptr, &mut keys, self.held, Instant::now());
        } else {
            self.repeat = Repeat::default();
        }
        let keyboard = keys.up || keys.down || keys.enter || keys.left || keys.right;
        if pointer.dx != 0. || pointer.dy != 0. || pointer.left_pressed || pointer.wheel != 0 {
            self.inspect_hover = true;
        }
        if keyboard || self.text.numeric() {
            self.inspect_hover = false;
        }
        let (mut selected, missing) = keyboard_row(
            &view,
            keys,
            self.selected_item_ptr,
            self.remote,
            &mut self.scroll_units,
            viewport,
            keyboard || self.reveal || filter_changed,
        );
        self.reveal = false;
        let stale = missing && !filter_changed && (self.selected_id.is_some() || self.remote.is_some());
        if let Some(i) = selected {
            let row = &view.rows[i];
            if !stale && !keys.up && !keys.down && keyboard {
                if let Some(item) = row.item {
                    if keys.enter && text::numeric_value(item, snap.is_pengvin).is_some() {
                        out.text = Some(TextRequest::Numeric(item.ptr));
                    } else {
                        out.mutation = step_item(item, keys, snap.is_pengvin);
                    }
                } else if keys.enter {
                    destination = Some(row.id);
                }
            }
        }

        // Sticky section strip. Paging the strip is independent of list scrolling.
        let strip = Rect::new(list.x, inspector.y, list.w, 32. * s);
        let active = view.current(self.scroll_units);
        let slots = ((strip.w - 60. * s) / (110. * s)).floor().max(1.) as usize;
        let overflow = view.sections.len() > slots;
        let end = view.sections.len().saturating_sub(slots);
        if keyboard || (over_list && pointer.wheel != 0) {
            self.chip_start = active.min(end);
        }
        self.chip_start = self.chip_start.min(end);
        let mut available = strip;
        if overflow {
            for (prev, x, label) in [(true, strip.x, "<"), (false, strip.x + strip.w - 28. * s, ">")] {
                let r = Rect::new(x, strip.y, 28. * s, strip.h);
                body(surface, r, label, 16. * s, if over(r) { theme.accent } else { theme.text_muted }, 1);
                if browsing && click(r) {
                    self.chip_start =
                        if prev { self.chip_start.saturating_sub(1) } else { (self.chip_start + 1).min(end) };
                }
            }
            available.x += 30. * s;
            available.w -= 60. * s;
        }
        if view.sections.is_empty() {
            let name = snap.tabs.get(snap.active_tab).map_or("", |t| t.label.as_str());
            body(surface, strip, name, 15. * s, theme.text_primary, 0);
        }
        let pitch = available.w / view.sections.len().clamp(1, slots) as f32;
        for (i, section) in view.sections.iter().enumerate().skip(self.chip_start).take(slots) {
            let chip = Rect::new(available.x + pitch * (i - self.chip_start) as f32, strip.y, pitch - 8. * s, strip.h);
            let marked = i == active || over(chip);
            let chip_label = short_chip_label(section.title);
            body(surface, chip, chip_label, 14. * s, if marked { theme.text_primary } else { theme.text_muted }, 0);
            if marked {
                surface.rect(chip.x, chip.y + chip.h - 2. * s, chip.w, 2. * s, theme.accent.to_array(), 0.);
            }
            if browsing && click(chip) {
                self.scroll_units = section.top;
                selected = view
                    .rows
                    .iter()
                    .enumerate()
                    .skip(section.first)
                    .take_while(|(j, _)| view.sections.get(i + 1).is_none_or(|next| *j < next.first))
                    .find(|(_, r)| r.navigable)
                    .map(|(j, _)| j);
                self.inspect_hover = false;
            }
        }
        if let Some(i) = selected {
            let row = &view.rows[i];
            self.remote = row.item.is_none().then_some(row.id);
            self.selected_item_ptr = row.item.map_or(0, |r| r.ptr);
            self.selected_id = row.item.map(|_| row.id);
        } else {
            self.selected_item_ptr = 0;
            self.selected_id = None;
            self.remote = None;
        }
        self.scroll_units = self.scroll_units.clamp(0., max_scroll);
        if over_list && pointer.wheel != 0 && self.dragging_ptr.is_none() {
            let wheel_target = view.rows.iter().find_map(|r| {
                let item = r.item?;
                let (_, ctrl) = row_zones(row_rect(list, s, r.top - self.scroll_units), s);
                (self.shift && over(ctrl) && editable(item) && Value::read(item).is_some()).then_some(item)
            });
            if let Some(item) = wheel_target {
                out.mutation = adjust(item, pointer.wheel);
            } else {
                self.scroll_units = (self.scroll_units - pointer.wheel as f32 * ROW_PITCH).clamp(0., max_scroll);
            }
        }
        let scrollbar = Scrollbar::new(list, s, view.height, viewport);
        if let Some(bar) = &scrollbar {
            let thumb = bar.thumb(self.scroll_units);
            if browsing && click(bar.hit) {
                self.thumb_grab = Some(if (thumb.y..=thumb.y + thumb.h).contains(&pointer.y) {
                    pointer.y - thumb.y
                } else {
                    thumb.h * 0.5
                });
            }
            if let Some(grab) = self.thumb_grab {
                self.scroll_units = bar.scroll_at(pointer.y - grab);
            }
        } else {
            self.thumb_grab = None;
        }

        let mut hovered = None;
        surface.push_clip(list.x, list.y, list.w, list.h);
        if view.rows.is_empty() {
            let r = Rect::new(list.x, list.y, list.w, 46. * s);
            if self.text.query().is_empty() {
                body(surface, r, "This category uses the stock view.", 14. * s, theme.text_muted, 0);
                let open = Rect::new(list.x, r.y + r.h, 190. * s, 40. * s);
                draw_wayfinding_bar(surface, open, wash(theme));
                body(surface, open, "Open in Stock UI", 14. * s, theme.text_primary, 1);
                if click(open) {
                    out.toggle_custom_mode = true;
                }
            } else {
                body(surface, r, "No matches in visited categories", 14. * s, theme.text_muted, 0);
            }
        }
        for sec in &view.sections {
            let y = list.y + (sec.top - self.scroll_units) * s;
            if y >= list.y - 1. && y + SECTION_H * s <= list.y + list.h + 1. {
                display(
                    surface,
                    fonts,
                    Rect::new(list.x, y, list.w, (SECTION_H - 4.) * s),
                    sec.title,
                    25. * s,
                    theme.text_primary,
                    0,
                );
                draw_hairline(surface, list.x, y + (SECTION_H - SECTION_RULE_INSET) * s, list.w, theme);
            }
        }
        for entry in &view.rows {
            let row = row_rect(list, s, entry.top - self.scroll_units);
            if row.y < list.y - 1. || row.y + row.h > list.y + list.h + 1. {
                continue;
            }
            let hover = over_list && over(row);
            let (mut label, ctrl) = row_zones(row, s);
            let Some(item) = entry.item else {
                draw_setting_row(surface, row, self.remote == Some(entry.id), hover);
                body(surface, label, entry.title, 14. * s, theme.text_primary, 0);
                body(surface, ctrl, "Open category  ›", 14. * s, theme.text_muted, 2);
                if hover && pointer.left_pressed {
                    destination = Some(entry.id);
                }
                continue;
            };
            let enabled = editable(item);
            let pressed = hover && enabled && pointer.left_pressed;
            if hover {
                hovered = Some(item);
            }
            if pressed {
                self.selected_item_ptr = item.ptr;
                self.selected_id = Some(entry.id);
                self.remote = None;
            }
            let focused = !searching && self.selected_item_ptr == item.ptr && enabled;
            draw_setting_row(surface, row, focused, hover);
            let c = if focused {
                BONE
            } else if enabled {
                theme.text_primary
            } else {
                disabled(theme)
            };
            let gutter = (55. * s).min(label.w * 0.25);
            label.w -= gutter;
            let undo = Rect::new(label.x + label.w, row.y, gutter, row.h);
            body(surface, label, &item.title, 14. * s, c, 0);
            let dirty = self.session.dirty(entry.id);
            if dirty {
                surface.rect(row.x + 3. * s, row.y + row.h * 0.3, 3. * s, row.h * 0.4, theme.accent.to_array(), 0.);
                if (hover || focused) && enabled {
                    body(surface, undo, "Revert", 12. * s, if over(undo) { theme.accent } else { theme.text_muted }, 1);
                }
            }
            if dirty && pressed && over(undo) {
                out.mutation = self.session.revert(snap, entry.id);
            }
            let activate = pressed && !(dirty && over(undo));
            if let Some(draft) = self.text.readout(item.ptr) {
                draw_wayfinding_bar(surface, ctrl, wash(theme));
                let size = if draft.len() > 19 { 12. * s } else { 15. * s };
                body(
                    surface,
                    ctrl,
                    caret_window(surface, ctrl, &draft, size),
                    size,
                    if self.text.invalid() { theme.danger } else { theme.accent },
                    1,
                );
                continue;
            }
            let value = value_text(item);
            use SettingValueKind::*;
            match item.kind {
                Bool(on) => {
                    draw_toggle(surface, ctrl, s, on, enabled, theme);
                    body(surface, Rect { w: ctrl.w - 44. * s, ..ctrl }, &value, 14. * s, c, 2);
                    if activate {
                        out.mutation = Value::Bool(!on).mutation(item);
                    }
                }
                Float { .. } | IntSlider { .. } => {
                    let (val, min, max) = slider_values(item);
                    let span = max - min;
                    let norm = if span > 0. { ((val - min) / span) as f32 } else { 0. };
                    let track = draw_editorial_slider(surface, ctrl, s, theme, norm, &value, enabled);
                    if activate && over(ctrl) {
                        if pointer.x <= track.x + track.w + 6. * s {
                            self.dragging_ptr = Some(item.ptr);
                            self.last_drag = None;
                        } else if text::numeric_value(item, snap.is_pengvin).is_some() {
                            out.text = Some(TextRequest::Numeric(item.ptr));
                        }
                    }
                    if browsing
                        && enabled
                        && span > 0.
                        && self.dragging_ptr == Some(item.ptr)
                        && (pointer.left_down || pointer.left_pressed || pointer.left_released)
                    {
                        let fraction = ((pointer.x - track.x) / track.w).clamp(0., 1.);
                        let next = min + span * f64::from(fraction);
                        let mutation = match item.kind {
                            Float { .. } => text::snap_float(item, next),
                            _ => text::snap_int(item, next.round() as i128),
                        };
                        if mutation != self.last_drag {
                            self.last_drag = mutation;
                            out.mutation = mutation;
                        }
                    }
                }
                Int { .. } | HashEnum { .. } => {
                    let w = (28. * s).min(ctrl.w * 0.24);
                    let field = Rect::new(ctrl.x + w, ctrl.y, ctrl.w - 2. * w, ctrl.h);
                    body(surface, field, &value, 14. * s, c, 1);
                    if activate && over(field) && text::numeric_value(item, snap.is_pengvin).is_some() {
                        out.text = Some(TextRequest::Numeric(item.ptr));
                    }
                    for (i, sign) in ["<", ">"].into_iter().enumerate() {
                        let hit = Rect::new(ctrl.x + i as f32 * (ctrl.w - w), ctrl.y, w, ctrl.h);
                        body(
                            surface,
                            hit,
                            sign,
                            16. * s,
                            if hover && enabled && over(hit) { theme.accent } else { c },
                            1,
                        );
                        if activate && over(hit) {
                            out.mutation = step_item(
                                item,
                                MenuKeys { left: i == 0, right: i == 1, ..Default::default() },
                                snap.is_pengvin,
                            );
                        }
                    }
                }
                Action | Preview | Unknown(_) => {
                    body(surface, ctrl, &value, 14. * s, c, 2);
                    if activate && over(ctrl) {
                        out.mutation = step_item(item, MenuKeys { enter: true, ..Default::default() }, snap.is_pengvin);
                    }
                }
            }
        }
        surface.pop_clip();
        if pointer.left_released {
            self.dragging_ptr = None;
            self.last_drag = None;
            self.thumb_grab = None;
        }
        if let Some(bar) = scrollbar {
            let track = bar.track;
            let thumb = bar.thumb(self.scroll_units);
            surface.rect(track.x, track.y, track.w, track.h, theme.surface_border.to_array(), 2. * s);
            surface.rect(
                thumb.x,
                thumb.y,
                thumb.w,
                thumb.h,
                if self.thumb_grab.is_some() { theme.accent } else { theme.text_muted }.to_array(),
                2. * s,
            );
        }

        surface.rect(inspector.x - 14. * s, inspector.y, 1., inspector.h, theme.surface_border.to_array(), 0.);
        let over_inspector = over(inspector);
        let crossing = interactive
            && pointer.x > list.x + list.w
            && pointer.x < inspector.x
            && pointer.y >= inspector.y
            && pointer.y <= inspector.y + inspector.h;
        if (over_inspector || crossing) && self.inspect_hover && self.inspector_ptr != 0 {
            hovered = view.rows.iter().filter_map(|r| r.item).find(|i| i.ptr == self.inspector_ptr);
        }
        let inspect = inspected_item(
            view.rows.iter().filter_map(|r| r.item),
            self.selected_item_ptr,
            hovered,
            self.inspect_hover && self.dragging_ptr.is_none(),
        );
        if let Some(item) = inspect.filter(|_| self.remote.is_none() || hovered.is_some()) {
            if self.inspector_ptr != item.ptr {
                self.inspector_ptr = item.ptr;
                self.inspector_scroll = 0.;
            }
            if over_inspector {
                self.inspector_scroll -= pointer.wheel as f32 * 42. * s;
            }
            let reset = snap.restore_focused(Some(item.ptr));
            let mut area = inspector;
            if let Some(action) = reset {
                area.h -= 44. * s;
                let r = Rect::new(area.x, area.y + area.h + 4. * s, area.w, 40. * s);
                if over(r) {
                    draw_wayfinding_bar(surface, r, wash(theme));
                }
                body(surface, r, "Restore default", 14. * s, theme.text_primary, 0);
                if browsing && click(r) {
                    out.mutation = Some(action);
                }
            }
            draw_inspector(
                surface,
                fonts,
                area,
                item,
                s,
                theme,
                &mut self.inspector_scroll,
                self.session.baseline(snap.id(item)),
                snap.is_pengvin,
            );
        } else if let Some(row) = view.rows.iter().find(|r| Some(r.id) == self.remote) {
            display(surface, fonts, Rect { h: 38. * s, ..inspector }, row.title, 28. * s, theme.text_primary, 0);
            body(
                surface,
                Rect::new(inspector.x, inspector.y + 44. * s, inspector.w, 36. * s),
                "Open category to see live values",
                14. * s,
                theme.text_muted,
                0,
            );
        }

        let summary = Rect::new(list.x, list.y + list.h + 6. * s, list.w, 34. * s);
        let changed = self.session.count();
        let mut revert_all = false;
        if self.text.numeric() {
            body(
                surface,
                summary,
                if self.text.invalid() { "Enter a valid number" } else { "Enter to save    Esc to cancel" },
                14. * s,
                if self.text.invalid() { theme.danger } else { theme.text_muted },
                0,
            );
        } else {
            draw_hairline(surface, summary.x, summary.y, summary.w, theme);
            let status = if self.session.interrupted() && changed > 0 {
                "Some changes could not be reverted".to_owned()
            } else if self.text.active() {
                if self.text.query().is_empty() {
                    format!("Search across {} visited categories", self.session.coverage())
                } else {
                    format!("{} results in {} searched categories", view.rows.len(), self.session.coverage())
                }
            } else {
                "Shift + wheel over a control to adjust".to_owned()
            };
            body(surface, Rect { w: summary.w * 0.58, ..summary }, &status, 13. * s, theme.text_muted, 0);
            if changed > 0 {
                let button = Rect::new(summary.x + summary.w - 96. * s, summary.y, 96. * s, summary.h);
                body(
                    surface,
                    Rect::new(summary.x + summary.w * 0.58, summary.y, summary.w * 0.42 - button.w, summary.h),
                    &format!("{changed} changed"),
                    13. * s,
                    theme.text_primary,
                    1,
                );
                if over(button) {
                    draw_wayfinding_bar(surface, button, wash(theme));
                }
                body(
                    surface,
                    button,
                    if self.session.running() { "Reverting" } else { "Revert All" },
                    14. * s,
                    theme.accent,
                    1,
                );
                revert_all = !self.session.running() && click(button);
            }
        }
        let footer = grid.footer(surface.height);
        let hint = grid.dismissal(surface.height);
        let legend = if searching {
            [("↑", "↓", "Select"), ("Enter", "", "Jump"), ("", "", ""), ("", "", "")]
        } else {
            let enter_verb = inspect
                .filter(|it| matches!(it.kind, SettingValueKind::Action))
                .map(|it| crate::custom_pengvin::action_verb(it, snap.is_pengvin))
                .unwrap_or("Edit");
            [("Q", "E", "Category"), ("↑", "↓", "Navigate"), ("←", "→", "Adjust"), ("Enter", "", enter_verb)]
        };
        draw_footer_legend(
            surface,
            Rect { w: hint.x - footer.x, ..footer },
            s,
            theme,
            legend,
        );
        draw_hairline(surface, hint.x, hint.y - 7. * s, hint.w, theme);
        let back = crate::custom_pengvin::mods_back(snap).filter(|_| !self.text.active());
        if let Some(action) = back
            && over(hint)
        {
            draw_wayfinding_bar(surface, hint, wash(theme));
            if pointer.left_pressed {
                out.mutation = Some(action);
            }
        }
        let dismiss = if self.text.numeric() {
            "Cancel"
        } else if self.text.active() {
            "Clear"
        } else {
            "Back"
        };
        draw_shortcut(surface, hint, s, theme, ("Esc", "", dismiss));
        if let Some(id) = destination
            && let Some(tab) = snap.tabs.iter().find(|t| t.id == id.tab)
        {
            self.session.jump(id);
            out.select_tab = Some(tab.index);
        }
        if revert_all {
            self.session.start(snap);
        }
        if out.select_tab.is_some() || out.toggle_custom_mode || out.pack_changed || revert_all {
            out.text = Some(TextRequest::Close);
        }
        out
    }
}

// Keep the insertion point visible on long Unicode queries and wide values.
fn caret_window<'a>(ov: &Overlay, area: Rect, text: &'a str, size: f32) -> &'a str {
    let Some(caret) = text.rfind('|') else {
        return text;
    };
    let scale = body_scale(ov, size);
    let prefix = &text[..=caret];
    if ov.measure(prefix, scale).0 <= area.w - size {
        return text;
    }
    let indices: Vec<_> = prefix.char_indices().map(|(i, _)| i).collect();
    let first = indices.partition_point(|&i| ov.measure(&prefix[i..], scale).0 > area.w - size);
    &text[indices.get(first).copied().unwrap_or(caret)..]
}

fn row_rect(list: Rect, s: f32, top: f32) -> Rect {
    Rect::new(list.x, list.y + (top + 3.) * s, list.w, (ROW_PITCH - 6.) * s)
}

const SECTION_H: f32 = 32.;
const SECTION_RULE_INSET: f32 = 5.;
const ROW_PITCH: f32 = 50.;
const SECTION_GAP: f32 = 6.;

fn category_state(current: bool, hover: bool) -> RailState {
    match (current, hover) {
        (_, true) => RailState::Focused,
        (true, false) => RailState::Parent,
        _ => RailState::Idle,
    }
}

struct Scrollbar {
    track: Rect,
    hit: Rect,
    thumb_h: f32,
    max_scroll: f32,
}

impl Scrollbar {
    fn new(list: Rect, s: f32, total: f32, viewport: f32) -> Option<Self> {
        if total <= viewport {
            return None;
        }
        let track = Rect::new(list.x + list.w + 7. * s, list.y, 4. * s, list.h);
        Some(Self {
            track,
            hit: Rect { x: track.x - 5. * s, w: 14. * s, ..track },
            thumb_h: (list.h * viewport / total).max(22. * s).min(list.h),
            max_scroll: total - viewport,
        })
    }

    fn thumb(&self, scroll: f32) -> Rect {
        let y = self.track.y + scroll / self.max_scroll * (self.track.h - self.thumb_h);
        Rect { y, h: self.thumb_h, ..self.track }
    }

    fn scroll_at(&self, y: f32) -> f32 {
        ((y - self.track.y) / (self.track.h - self.thumb_h).max(1.)).clamp(0., 1.) * self.max_scroll
    }
}

pub(crate) struct SettingsLayout {
    grid: EditorialGrid,
    pub(crate) rail: LeftRail,
    pub(crate) list: Rect,
    pub(crate) inspector: Rect,
    pub(crate) stock: Rect,
    cycle: Rect,
}
impl SettingsLayout {
    pub(crate) fn new(w: f32, h: f32) -> Self {
        let grid = EditorialGrid::new(w, h);
        let rail = LeftRail::new(grid, h);
        let s = rail.scale;
        let x = rail.bounds.x + rail.bounds.w + 24. * s;
        let right = grid.content_x + grid.content_w;
        let top = rail.bounds.y;
        let height = (grid.footer(h).y - top - 26. * s).max(1.);
        let inspector_w = (298. * s).min(grid.content_w * 0.27);
        let inspector = Rect::new(right - inspector_w, top, inspector_w, height);
        let stock = Rect::new(inspector.x + inspector.w - 100. * s, top - 64. * s, 100. * s, 36. * s);
        let pack_w = (360. * s).min((stock.x - x) * 0.60);
        Self {
            grid,
            rail,
            inspector,
            stock,
            list: Rect::new(x, top + 38. * s, inspector.x - x - 40. * s, (height - 78. * s).max(1.)),
            cycle: Rect::new(stock.x - pack_w - 8. * s, stock.y, pack_w, stock.h),
        }
    }
}

#[cfg(test)]
pub(crate) fn settings_test_rail(w: f32, h: f32) -> LeftRail {
    SettingsLayout::new(w, h).rail
}

fn row_zones(row: Rect, s: f32) -> (Rect, Rect) {
    let pad = (12. * s).min(row.w * 0.04);
    let control = Rect::new(row.x + row.w * 0.60 - pad, row.y, row.w * 0.40, row.h);
    (Rect::new(row.x + pad, row.y, control.x - row.x - 2. * pad, row.h), control)
}

fn editable(item: &SettingItemInfo) -> bool {
    !item.disabled && item.state == 0 && !matches!(item.kind, SettingValueKind::Preview | SettingValueKind::Unknown(_))
}

fn inspected_item<'a>(
    rows: impl Iterator<Item = &'a SettingItemInfo> + Clone,
    focus: usize,
    hovered: Option<&'a SettingItemInfo>,
    prefer_hover: bool,
) -> Option<&'a SettingItemInfo> {
    let focused = rows.clone().find(|i| i.ptr == focus);
    if prefer_hover { hovered.or(focused) } else { focused.or(hovered) }
        .or_else(|| rows.clone().find(|i| editable(i)))
        .or_else(|| rows.into_iter().next())
}

fn slider_values(item: &SettingItemInfo) -> (f64, f64, f64) {
    match item.kind {
        SettingValueKind::Float { val, min, max, .. } => (val.into(), min.into(), max.into()),
        SettingValueKind::IntSlider { val, min, max, .. } => (val as f64, min as f64, max as f64),
        _ => unreachable!(),
    }
}

fn short_chip_label(title: &str) -> &str {
    if title.eq_ignore_ascii_case("report a problem") {
        "Report"
    } else {
        title
    }
}

fn value_text(item: &SettingItemInfo) -> std::borrow::Cow<'_, str> {
    if matches!(item.kind, SettingValueKind::Action) {
        return crate::custom_pengvin::action_verb(item, item.action_hash != 0).into();
    }
    // Prefer a native choice label to a generic On/Off or a raw index.
    if matches!(item.kind, SettingValueKind::Bool(_) | SettingValueKind::Int { .. } | SettingValueKind::HashEnum { .. })
    {
        let label = crate::custom_pengvin::value_label(item);
        if !label.is_empty() && label.parse::<i128>().is_err() {
            return label.into();
        }
        if let Some(fb) = crate::custom_pengvin::pengvin_value_fallback(item) {
            return fb.into();
        }
        if !label.is_empty() {
            return label.into();
        }
    }
    if !item.display_value.trim().is_empty() {
        return item.display_value.as_str().into();
    }
    let live = crate::custom_pengvin::value_label(item);
    if !live.is_empty() {
        return live.into();
    }
    use SettingValueKind::*;
    match item.kind {
        Bool(on) => if on { "On" } else { "Off" }.into(),
        Int { val, .. } | IntSlider { val, .. } => val.to_string().into(),
        Float { val, .. } => format!("{val:.2}").into(),
        HashEnum { idx, max, .. } => format!("{} / {}", i64::from(idx) + 1, i64::from(max) + 1).into(),
        Action => "Open".into(),
        Preview => "Preview".into(),
        Unknown(_) => "...".into(),
    }
}

fn inspector_metadata(item: &SettingItemInfo) -> Vec<(&'static str, String)> {
    use SettingValueKind::*;
    let mut values = Vec::new();
    if !matches!(item.kind, Action | Preview | Unknown(_)) {
        values.push(("Current", value_text(item).into_owned()));
    }
    let range = match item.kind {
        Float { min, max, step, .. } => Some((format!("{min} – {max}"), step.to_string())),
        IntSlider { min, max, step, .. } => Some((format!("{min} – {max}"), step.to_string())),
        Int { min, max, step, val }
            if item.options.iter().all(|s| s.trim().parse::<i128>().is_ok())
                && value_text(item).trim().parse::<i128>() == Ok(val)
                && (item.live_value.is_empty() || item.live_value.trim().parse::<i128>() == Ok(val)) =>
        {
            Some((format!("{min} – {max}"), step.to_string()))
        }
        _ => None,
    };
    if let Some((range, step)) = range {
        values.extend([("Range", range), ("Step", step)]);
    }
    values
}

// Native descriptions may place successive "Label: explanation" clauses on
// one line. Keep each label with its explanation without hardcoding choices.
fn paragraphs(text: &str) -> Vec<&str> {
    let mut paragraphs = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let mut from = 0;
        for (end, _) in line.match_indices(':') {
            let Some(label) = line[..end].split_whitespace().next_back() else {
                continue;
            };
            if !line[..end].ends_with(label)
                || !label.chars().all(char::is_alphabetic)
                || !line[end + 1..].starts_with(char::is_whitespace)
            {
                continue;
            }
            let start = end - label.len();
            let prefix = line[from..start].trim_end();
            if prefix.ends_with(['.', '!', '?']) || prefix.contains(':') {
                paragraphs.push(prefix);
                from = start;
            }
        }
        if !line.is_empty() {
            paragraphs.push(&line[from..]);
        }
    }
    paragraphs
}

fn draw_inspector(
    ov: &Overlay,
    fonts: &mut CustomFontCache,
    r: Rect,
    item: &SettingItemInfo,
    s: f32,
    t: &ResolvedTheme,
    scroll: &mut f32,
    baseline: Option<&str>,
    pengvin: bool,
) {
    let scale = body_scale(ov, 14. * s);
    let wrap = |text: &str| {
        let mut lines = Vec::new();
        for para in paragraphs(text) {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.extend(crate::custom_help::split_to_width(ov, para, r.w, scale).into_iter().map(str::to_owned));
        }
        lines
    };
    let mut desc = wrap(&item.desc);
    if pengvin {
        let note = match item.native.title {
            crate::custom_pengvin::GRAPHICS_PRESET => Some("Confirm the preset before replacing graphics settings."),
            // ABI verified pengvin_menu/page/tabs.rs: output resolution is confirmed on Back.
            0x5056_0203 => Some("Confirm the new resolution on Back."),
            _ => None,
        };
        if let Some(note) = note {
            desc.extend(wrap(note));
        }
    }
    let reason = if item.disabled || item.state != 0 {
        wrap(if item.disabled_reason.is_empty() { "Unavailable" } else { &item.disabled_reason })
    } else {
        Vec::new()
    };
    let mut values = inspector_metadata(item);
    if let Some(original) = baseline {
        values.insert(1.min(values.len()), ("Baseline", original.to_owned()));
    }
    // Keep both exact integer endpoints legible even for a full-width u64.
    if let Some(i) = values.iter().position(|(name, val)| *name == "Range" && ov.measure(val, scale).0 > r.w * 0.64)
        && let Some((lo, hi)) = values[i].1.split_once(" – ")
    {
        let endpoints = [("Minimum", lo.to_owned()), ("Maximum", hi.to_owned())];
        values.splice(i..=i, endpoints);
    }
    let titles = wrap_text(&item.title, |line| fonts.measure_named(ov, crate::render::DISPLAY, line, 31. * s).0 <= r.w);
    let pitch = |line: &String| if line.is_empty() { 8. } else { 22. };
    let reason_gap = if !reason.is_empty() && !desc.is_empty() { 10. } else { 0. };
    let height = (28.
        + reason_gap
        + titles.len() as f32 * 38.
        + reason.iter().chain(&desc).map(pitch).sum::<f32>()
        + values.len() as f32 * 30.)
        * s;
    *scroll = scroll.clamp(0., (height - r.h).max(0.));
    ov.push_clip(r.x, r.y, r.w, r.h);
    let mut y = r.y - *scroll;
    for line in titles {
        display(ov, fonts, Rect::new(r.x, y, r.w, 38. * s), &line, 31. * s, t.text_primary, 0);
        y += 38. * s;
    }
    y += 10. * s;
    for (lines, color, gap) in [(&reason, t.danger, 0.), (&desc, t.text_muted, reason_gap)] {
        y += gap * s;
        for line in lines {
            ov.text(r.x, y, line, scale, color.to_array(), 0);
            y += pitch(line) * s;
        }
    }
    y += 18. * s;
    for (label, val) in values {
        body(ov, Rect::new(r.x, y, r.w * 0.35, 30. * s), label, 13. * s, t.text_muted, 0);
        body(ov, Rect::new(r.x + r.w * 0.36, y, r.w * 0.64, 30. * s), &val, 14. * s, t.text_primary, 2);
        y += 30. * s;
    }
    ov.pop_clip();
}

fn wrap_text(text: &str, mut fits: impl FnMut(&str) -> bool) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            if !cur.is_empty() && !fits(&format!("{cur} {word}")) {
                lines.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        if !cur.is_empty() {
            lines.push(cur);
        } else if para.trim().is_empty() {
            lines.push(String::new());
        }
    }
    lines
}

/// Distinguishes native integer sliders (e.g. Audio `0..10` stored as small ints in `TPL_FLOAT`)
/// from IEEE-754 float sliders.
pub fn is_small_int_slider_raw(raw_max: u32) -> bool {
    raw_max > 0 && raw_max < 0x0080_0000
}

/// True when a numeric template with `format_hash == FMT_BOOL_ON_OFF` represents an On/Off toggle.
pub fn is_bool_formatted_range(format_hash: u32, min: i32, max: i32) -> bool {
    format_hash == FMT_BOOL_ON_OFF && min == 0 && max == 1
}

/// Enumerates stepped integer option values in `min..=max` (capped at `cap`) and returns `(values, selected_idx)`.
pub fn enumerate_int_options(min: i128, max: i128, step: i128, val: i128, cap: usize) -> (Vec<i128>, usize) {
    let s = step.max(1);
    let mut values = Vec::new();
    let mut cur = min;
    while cur <= max && values.len() < cap {
        values.push(cur);
        match cur.checked_add(s) {
            Some(next) => cur = next,
            None => break,
        }
    }
    if values.is_empty() {
        values.push(val);
    }
    let selected_idx = values.iter().position(|&v| v == val).unwrap_or_else(|| {
        let max_i = values.len().saturating_sub(1);
        ((val.saturating_sub(min)) / s).clamp(0, max_i as i128) as usize
    });
    (values, selected_idx)
}

/// Unpacks a `SettingItem<u8>` word at `+0x68` (`0x1423a138e`: `[val, min, max, step]` bytes).
pub fn unpack_u8_setting_word(raw_word: u32) -> (i32, i32, i32, i32) {
    let b = raw_word.to_le_bytes();
    (i32::from(b[0]), i32::from(b[1]), i32::from(b[2]).max(i32::from(b[1])), i32::from(b[3]).max(1))
}

const MAX_CHOICES: usize = 256;

#[derive(PartialEq, Eq)]
struct LabelScope {
    generation: u64,
    vm: usize,
    is_pengvin: bool,
    tab: usize,
    tab_id: Option<u32>,
}

#[derive(Default)]
pub(crate) struct SettingsOptionCache {
    scope: Option<LabelScope>,
    rows: HashMap<usize, RowLabels>,
}

#[derive(Default)]
struct RowLabels {
    title: String,
    template: u32,
    format: u32,
    range: (i128, i128, i128),
    values: HashMap<i128, String>,
}

impl SettingsOptionCache {
    pub fn clear(&mut self) {
        self.scope = None;
        self.rows.clear();
    }

    pub fn generation(&self) -> Option<u64> {
        self.scope.as_ref().map(|s| s.generation)
    }

    // Resolve only after collecting the entire VM. The text reader has no item ID,
    // so a repeated title cannot safely supply a label to either item.
    pub fn enrich(
        &mut self,
        snap: &mut SettingsSnapshot,
        generation: u64,
        live: &HashMap<String, String>,
        convert: impl Fn(u32, i32) -> Option<String>,
    ) {
        let scope = LabelScope {
            generation,
            vm: snap.vm_ptr,
            is_pengvin: snap.is_pengvin,
            tab: snap.active_tab,
            tab_id: snap.tabs.iter().find(|t| t.index == snap.active_tab).map(|t| t.id),
        };
        if self.scope.as_ref() != Some(&scope) {
            self.clear();
            self.scope = Some(scope);
        }
        let mut titles = HashSet::new();
        let mut duplicates = HashSet::new();
        for item in snap.sections.iter().flat_map(|s| &s.items) {
            if !titles.insert(&item.title) {
                duplicates.insert(item.title.clone());
            }
        }
        let mut previous = std::mem::take(&mut self.rows);
        for item in snap.sections.iter_mut().flat_map(|s| &mut s.items) {
            let unique = !duplicates.contains(&item.title);
            item.live_value =
                live.get(&item.title).filter(|s| unique && !s.trim().is_empty()).cloned().unwrap_or_default();
            let range = match item.kind {
                SettingValueKind::Int { min, max, step, .. } => (min, max, step),
                SettingValueKind::HashEnum { max, .. } => (0, i128::from(max), 1),
                SettingValueKind::Unknown(_) => {
                    item.display_value.clone_from(&item.live_value);
                    continue;
                }
                _ => continue,
            };
            let mut row = previous
                .remove(&item.ptr)
                .filter(|r| {
                    unique
                        && r.title == item.title
                        && r.template == item.template_hash
                        && r.format == item.format_hash
                        && r.range == range
                })
                .unwrap_or_else(|| RowLabels {
                    title: item.title.clone(),
                    template: item.template_hash,
                    format: item.format_hash,
                    range,
                    ..Default::default()
                });
            let labels = &mut row.values;
            match &item.kind {
                SettingValueKind::Int { val, min, max, step } => {
                    if !item.live_value.is_empty() {
                        labels.insert(*val, item.live_value.clone());
                    }
                    let resolve = |v| {
                        i32::try_from(v)
                            .ok()
                            .filter(|_| item.format_hash != 0 && !item.is_64bit)
                            .and_then(|v| convert(item.format_hash, v))
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| labels.get(&v).cloned())
                    };
                    item.display_value = resolve(*val).unwrap_or_else(|| val.to_string());
                    let (values, selected) = enumerate_int_options(*min, *max, *step, *val, MAX_CHOICES);
                    // A long numeric range has no complete choice list. Never publish a
                    // truncated list or point a selection at a different integer.
                    let complete = values
                        .last()
                        .is_some_and(|last| last.checked_add((*step).max(1)).is_none_or(|next| next > *max))
                        && values.get(selected) == Some(val);
                    item.option_count = if complete { values.len() } else { 0 };
                    item.selected_option = if complete { selected } else { 0 };
                    item.options = if item.option_count > 1 {
                        values.into_iter().map(resolve).collect::<Option<Vec<_>>>().unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                }
                SettingValueKind::HashEnum { label, idx, max } => {
                    item.display_value = if !item.live_value.is_empty() && label.starts_with("Option ") {
                        item.live_value.clone()
                    } else {
                        label.clone()
                    };
                    labels.insert(i128::from(*idx), item.display_value.clone());
                    let complete = (0..=*max).contains(idx) && *max < MAX_CHOICES as i32;
                    item.option_count = if complete { *max as usize + 1 } else { 0 };
                    item.selected_option = if complete { *idx as usize } else { 0 };
                    item.options = if item.option_count > 1 {
                        (0..item.option_count as i32)
                            .map(|i| labels.get(&i128::from(i)).cloned())
                            .collect::<Option<Vec<_>>>()
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                }
                _ => unreachable!(),
            }
            self.rows.insert(item.ptr, row);
        }
    }
}

// Copy title-owned data under the scene lock. Text and converter lookups can
// enter other subsystems and must run after releasing it.
struct RawSetting {
    native: NativeRow,
    item_ptr: usize,
    tpl: u32,
    action_hash: u32,
    format_hash: u32,
    alt_format_hash: u32,
    disabled_hash: u32,
    title_hash: u32,
    desc_hash: u32,
    state: u8,
    disabled: bool,
    is_64bit: bool,
    is_u8: bool,
    raw_fields: [u32; 5],
    kind: SettingValueKind,
}

struct RawSettings {
    active_tab: usize,
    is_pengvin: bool,
    tabs: Vec<SettingsTabInfo>,
    sections: Vec<(u32, Vec<RawSetting>)>,
}

// i128 covers both native domains. The SetInt64 payload is the exact eight bytes
// passed to the observer, including the high bit of an unsigned setting.
fn decode_wide(bytes: [u8; 8], unsigned: bool) -> i128 {
    if unsigned { u64::from_le_bytes(bytes).into() } else { i64::from_le_bytes(bytes).into() }
}

fn focused_row(mem: Memory, vm: usize) -> Option<usize> {
    let base = crate::fwui_hooks::title_base_addr();
    let index = unsafe { mem.read_val::<i32>(vm + VM_FOCUSED_INDEX) }?;
    if base == 0 || index < 0 {
        return None;
    }
    let (mut item, mut section, mut position) = (0usize, 0usize, -1i32);
    let args = [
        (vm + VM_ITEMS_OFF) as u64,
        index as u64,
        (&raw mut item) as u64,
        (&raw mut section) as u64,
        (&raw mut position) as u64,
    ];
    // ABI verified 0x14239c580: resolve visible (items*, index, item**, section**, i32*) -> bool.
    let found = unsafe { mem.call_win64(base + FN_RESOLVE_VISIBLE_ROW, &args) }.ok()?;
    (found as u8 != 0 && is_canonical_ptr(item)).then_some(item)
}

fn copy_settings_vm(mem: Memory, vm: usize) -> Option<RawSettings> {
    let tab_count = settings_tab_count(mem, vm)?;
    let tabs_arr = unsafe { mem.read_val::<usize>(vm + VM_TABS_PTR_ARR_OFF) }.filter(|&p| is_canonical_ptr(p))?;
    let active_tab = unsafe { mem.read_val::<u32>(vm + VM_ACTIVE_TAB_IDX_OFF) }? as usize;
    if active_tab >= tab_count {
        return None;
    }
    // Snapshot every tab under the same manager lock. A partial set would shift live indices.
    let tabs = (0..tab_count)
        .map(|idx| {
            let ptr = unsafe { mem.read_val::<usize>(tabs_arr + idx * 8) }.filter(|&p| is_canonical_ptr(p))?;
            let mut bytes = [0; 17];
            mem.read(ptr + VM_TAB_ID_OFF, &mut bytes).then(|| SettingsTabInfo::decode(idx, &bytes))
        })
        .collect::<Option<Vec<_>>>()?;
    let is_pengvin = tabs.iter().any(|tab| tab.id & PENGVIN_TAB_MASK == PENGVIN_TAB_TAG);

    let focus = focused_row(mem, vm);
    let items_obj = vm + VM_ITEMS_OFF;
    let sec_count = unsafe { mem.read_val::<u32>(items_obj + ITEMS_SEC_COUNT_OFF) }.unwrap_or(0).min(32) as usize;
    let sec_arr = unsafe { mem.read_val::<usize>(items_obj + ITEMS_SEC_ARR_OFF) }.unwrap_or(0);
    let mut sections = Vec::with_capacity(sec_count);

    if is_canonical_ptr(sec_arr) {
        for s_idx in 0..sec_count {
            let sec_addr = sec_arr + s_idx * SECTION_VEC_STRIDE;
            let count = unsafe { mem.read_val::<u32>(sec_addr + SEC_ITEM_COUNT_OFF) }.unwrap_or(0).min(128) as usize;
            let items_ptr = unsafe { mem.read_val::<usize>(sec_addr + SEC_ITEMS_PTR_OFF) }.unwrap_or(0);
            let sec_hash = unsafe { mem.read_val::<u32>(sec_addr + SEC_TITLE_HASH_OFF) }?;
            let mut items = Vec::with_capacity(count);
            if is_canonical_ptr(items_ptr) {
                for i_idx in 0..count {
                    let Some(item_ptr) =
                        (unsafe { mem.read_val::<usize>(items_ptr + i_idx * 8) }).filter(|&p| is_canonical_ptr(p))
                    else {
                        continue;
                    };
                    let state = unsafe { mem.read_val::<u8>(item_ptr + ITEM_STATE_OFF) }?;
                    if state == 2 {
                        continue; // Hidden row
                    }
                    let tpl = unsafe { mem.read_val::<u32>(item_ptr + ITEM_TEMPLATE_HASH_OFF) }?;
                    let format_hash = unsafe { mem.read_val::<u32>(item_ptr + ITEM_FORMAT_HASH_OFF) }?;
                    let alt_format_hash = unsafe { mem.read_val::<u32>(item_ptr + ITEM_ALT_FORMAT_HASH_OFF) }?;
                    let disabled_hash = unsafe { mem.read_val::<u32>(item_ptr + ITEM_DISABLED_HASH_OFF) }.unwrap_or(0);
                    let action_hash = unsafe { mem.read_val::<u32>(item_ptr + ITEM_ACTION_HASH_OFF) }.unwrap_or(0);
                    // PengActionItem ends at +0x60. Empty action placeholders have no callback.
                    let header_only = is_pengvin && tpl == TPL_ACTION;
                    let disabled = state == 1 || (header_only && action_hash == 0);
                    let base_addr = crate::fwui_hooks::title_base_addr();
                    let vt60_fn1 = (!header_only)
                        .then(|| unsafe { mem.read_val::<usize>(item_ptr + ITEM_VT60_OFF) })
                        .flatten()
                        .filter(|&vt| is_canonical_ptr(vt))
                        .and_then(|vt| unsafe { mem.read_val::<usize>(vt + 0x08) })
                        .filter(|&p| is_canonical_ptr(p));
                    let is_u8 = base_addr != 0 && vt60_fn1 == Some(base_addr + FN_ON_CHANGED_U8_RVA);
                    let is_64bit = base_addr != 0
                        && matches!(
                            vt60_fn1,
                            Some(f)
                                if f == base_addr + FN_ON_CHANGED_U64_RVA
                                    || f == base_addr + FN_ON_CHANGED_I64_RVA
                        );
                    let disabled = disabled || (!header_only && vt60_fn1.is_none());
                    let unsigned = is_64bit && vt60_fn1 == Some(base_addr + FN_ON_CHANGED_U64_RVA);
                    let mut raw_fields = [format_hash, 0, 0, 0, 0];
                    if !header_only {
                        let offsets = [ITEM_VALUE_OFF, ITEM_MIN_OFF, ITEM_MAX_OFF, ITEM_STEP_OFF];
                        for (field, offset) in raw_fields[1..].iter_mut().zip(offsets) {
                            if is_u8 && offset != ITEM_VALUE_OFF {
                                break;
                            }
                            *field = unsafe { mem.read_val::<u32>(item_ptr + offset) }?;
                        }
                    }
                    let title_hash = unsafe { mem.read_val::<u32>(item_ptr + ITEM_TITLE_HASH_OFF) }?;
                    let desc_hash = unsafe { mem.read_val::<u32>(item_ptr + ITEM_DESC_HASH_OFF) }.unwrap_or(0);
                    let kind = match tpl {
                        TPL_INT_A | TPL_INT_B | TPL_CTRL_SCHEME | TPL_ALT_3 | TPL_ALT_5 | TPL_ALT_9 | TPL_DEFAULT
                        | TPL_FLOAT
                            if is_64bit =>
                        {
                            let wide = |offset: usize| {
                                unsafe { mem.read_val::<[u8; 8]>(item_ptr + offset) }
                                    .map(|bytes| decode_wide(bytes, unsigned))
                            };
                            SettingValueKind::Int {
                                val: wide(ITEM_VALUE_OFF)?,
                                min: wide(ITEM_MIN64_OFF)?,
                                max: wide(ITEM_MAX64_OFF)?,
                                step: 1,
                            }
                        }
                        TPL_BOOL | TPL_BOOL_ALT => {
                            let v = raw_fields[1].to_le_bytes()[0] == 1;
                            SettingValueKind::Bool(v)
                        }
                        TPL_FLOAT if is_u8 => {
                            let (val, min, max, step) = unpack_u8_setting_word(raw_fields[1]);
                            SettingValueKind::IntSlider {
                                val: val.into(),
                                min: min.into(),
                                max: max.into(),
                                step: step.into(),
                            }
                        }
                        TPL_FLOAT => {
                            if is_small_int_slider_raw(raw_fields[3]) {
                                let val = raw_fields[1] as i32;
                                let min = raw_fields[2] as i32;
                                let max = raw_fields[3] as i32;
                                let step = (raw_fields[4] as i32).max(1);
                                SettingValueKind::IntSlider {
                                    val: val.into(),
                                    min: min.into(),
                                    max: max.into(),
                                    step: step.into(),
                                }
                            } else {
                                let val = f32::from_bits(raw_fields[1]);
                                let min = f32::from_bits(raw_fields[2]);
                                let max = f32::from_bits(raw_fields[3]);
                                let step = f32::from_bits(raw_fields[4]);
                                if val.is_finite()
                                    && min.is_finite()
                                    && max.is_finite()
                                    && min < max
                                    && step.is_finite()
                                    && step > 0.
                                {
                                    SettingValueKind::Float { val, min, max, step }
                                } else {
                                    SettingValueKind::Unknown(tpl)
                                }
                            }
                        }
                        TPL_INT_A | TPL_INT_B | TPL_CTRL_SCHEME | TPL_ALT_3 | TPL_ALT_5 | TPL_ALT_9 | TPL_DEFAULT => {
                            if tpl == TPL_INT_B && format_hash == 0 && alt_format_hash != 0 {
                                // Case-8 calibration/sub-screen items (`0x1423a4ff7`): e.g.
                                // Safe Zone (`is_u8`, packed `0x01010000`) and Brightness Calibration
                                // (`0..30`).
                                if is_u8 {
                                    SettingValueKind::Action
                                } else if raw_fields[3] > raw_fields[2] && raw_fields[3] <= 100 {
                                    SettingValueKind::IntSlider {
                                        val: i128::from(raw_fields[1] as i32),
                                        min: i128::from(raw_fields[2] as i32),
                                        max: i128::from(raw_fields[3] as i32),
                                        step: i128::from((raw_fields[4] as i32).max(1)),
                                    }
                                } else {
                                    SettingValueKind::Action
                                }
                            } else {
                                let (val, min, max, step) = if is_u8 {
                                    // ABI verified 0x1423a138e: u8 val/min/max/step packed at +0x68..+0x6B.
                                    unpack_u8_setting_word(raw_fields[1])
                                } else {
                                    let val = raw_fields[1] as i32;
                                    let min = raw_fields[2] as i32;
                                    let max = (raw_fields[3] as i32).max(min);
                                    let step = (raw_fields[4] as i32).max(1);
                                    (val, min, max, step)
                                };
                                if is_bool_formatted_range(format_hash, min, max)
                                    || (alt_format_hash == FMT_BOOL_ON_OFF && min == 0 && max == 1)
                                {
                                    SettingValueKind::Bool(val != 0)
                                } else {
                                    SettingValueKind::Int {
                                        val: val.into(),
                                        min: min.into(),
                                        max: max.into(),
                                        step: step.into(),
                                    }
                                }
                            }
                        }
                        TPL_HASH_ENUM => {
                            let idx = raw_fields[2] as i32;
                            let max = (raw_fields[4] as i32).max(0);
                            let label = String::new();
                            SettingValueKind::HashEnum { label, idx, max }
                        }
                        TPL_ACTION => SettingValueKind::Action,
                        TPL_CTRL_PREVIEW => SettingValueKind::Preview,
                        other => SettingValueKind::Unknown(other),
                    };
                    let reset_focused = focus == Some(item_ptr)
                        && state == 0
                        && !disabled
                        && !matches!(
                            kind,
                            SettingValueKind::Action | SettingValueKind::Unknown(_) | SettingValueKind::Preview
                        )
                        && (is_pengvin
                            || unsafe { mem.read_val::<usize>(item_ptr + ITEM_DESCRIPTOR) }
                                .is_some_and(is_canonical_ptr));
                    items.push(RawSetting {
                        native: NativeRow { section: sec_hash, title: title_hash, unsigned, reset_focused },
                        item_ptr,
                        tpl,
                        action_hash,
                        format_hash,
                        alt_format_hash,
                        disabled_hash,
                        title_hash,
                        desc_hash,
                        state,
                        disabled,
                        is_64bit,
                        is_u8,
                        raw_fields,
                        kind,
                    });
                }
            }
            sections.push((sec_hash, items));
        }
    }

    Some(RawSettings { active_tab, is_pengvin, tabs, sections })
}

/// Reads a safe, read-only snapshot of the live `SettingsVM` on the script `tick()` thread.
#[allow(dead_code)]
pub fn snapshot_settings_vm(mem: Memory, vm: usize) -> Option<SettingsSnapshot> {
    let empty = std::collections::HashMap::new();
    let mut cache = SettingsOptionCache::default();
    snapshot_settings_vm_with_labels(mem, vm, &empty, &mut cache)
}

/// Reads a live `SettingsVM` snapshot enriched with localized row value strings captured from the
/// alpha-hidden `SETTINGS_APP_HASH` `fwuiText` nodes (`title -> value_text`) and cached choice labels.
pub fn snapshot_settings_vm_with_labels(
    mem: Memory,
    vm: usize,
    live_labels: &std::collections::HashMap<String, String>,
    option_cache: &mut SettingsOptionCache,
) -> Option<SettingsSnapshot> {
    if vm < 0x10000 {
        return None;
    }
    let generation = crate::fwui_hooks::settings_list_generation();
    let raw = crate::fwui_hooks::with_settings_vm(mem, vm, || copy_settings_vm(mem, vm))?;
    let RawSettings { active_tab, is_pengvin, mut tabs, sections: raw_sections } = raw;
    // CText can re-enter the UI. Only owned metadata is accessible in this pass.
    for tab in &mut tabs {
        tab.localize(is_pengvin, |key| resolve_localized_text(mem, key));
    }
    let mut sections = Vec::with_capacity(raw_sections.len());
    for (sec_hash, rows) in raw_sections {
        let title =
            if sec_hash != 0 { resolve_localized_text(mem, sec_hash).unwrap_or_default() } else { String::new() };
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let RawSetting {
                native,
                item_ptr,
                tpl,
                action_hash,
                format_hash,
                alt_format_hash,
                disabled_hash,
                title_hash,
                desc_hash,
                state,
                disabled,
                is_64bit,
                is_u8,
                raw_fields,
                mut kind,
            } = row;
            if let SettingValueKind::HashEnum { label, idx, .. } = &mut kind {
                *label = resolve_localized_text(mem, raw_fields[1])
                    .unwrap_or_else(|| format!("Option {}", idx.saturating_add(1)));
            }
            let disabled_reason = if disabled && disabled_hash != 0 {
                resolve_localized_text(mem, disabled_hash).unwrap_or_default()
            } else {
                String::new()
            };
            let item_title = resolve_localized_text(mem, title_hash)
                .unwrap_or_else(|| format!("Setting {:04X}", title_hash & 0xFFFF));
            let item_desc =
                if desc_hash != 0 { resolve_localized_text(mem, desc_hash).unwrap_or_default() } else { String::new() };
            let converter_vt_rva =
                if format_hash != 0 { lookup_ui_converter(mem, format_hash).map(|(_, vt)| vt).unwrap_or(0) } else { 0 };
            let (display_value, options, option_count, selected_option) = match &kind {
                SettingValueKind::Bool(v) => (
                    if *v { "On" } else { "Off" }.to_owned(),
                    vec!["Off".to_owned(), "On".to_owned()],
                    2,
                    usize::from(*v),
                ),
                SettingValueKind::Float { val, min, max, .. } => {
                    let label = if format_hash != 0 {
                        format_via_ui_converter(
                            mem,
                            format_hash,
                            ConverterInput::Float { val: *val, min: *min, max: *max },
                        )
                        .unwrap_or_else(|| format!("{val:.2}"))
                    } else {
                        format!("{val:.2}")
                    };
                    (label, Vec::new(), 0, 0)
                }
                SettingValueKind::IntSlider { val, .. } => (format!("{val}"), Vec::new(), 0, 0),
                SettingValueKind::Int { .. } | SettingValueKind::HashEnum { .. } | SettingValueKind::Unknown(_) => {
                    (String::new(), Vec::new(), 0, 0)
                }
                SettingValueKind::Action if is_pengvin && action_hash == crate::custom_pengvin::MODS_BACK => {
                    ("Back".to_owned(), Vec::new(), 0, 0)
                }
                SettingValueKind::Action => (String::new(), Vec::new(), 0, 0),
                SettingValueKind::Preview => ("Preview".to_owned(), Vec::new(), 0, 0),
            };
            items.push(SettingItemInfo {
                native,
                ptr: item_ptr,
                action_hash,
                template_hash: tpl,
                format_hash,
                alt_format_hash,
                converter_vt_rva,
                state,
                disabled,
                disabled_reason,
                is_64bit,
                is_u8,
                raw_fields,
                title: item_title,
                desc: item_desc,
                display_value,
                live_value: String::new(),
                options,
                option_count,
                selected_option,
                kind,
            });
        }
        sections.push(SettingsSectionInfo { title, items });
    }

    let mut snap = SettingsSnapshot { vm_ptr: vm, active_tab, is_pengvin, tabs, sections };
    if generation != crate::fwui_hooks::settings_list_generation() {
        option_cache.clear();
        return None;
    }
    option_cache.enrich(&mut snap, generation, live_labels, |format, value| {
        format_via_ui_converter(mem, format, ConverterInput::Int(value))
    });
    Some(snap)
}

/// Applies a validated `SettingsMutation` directly on the script `tick()` thread, calling
/// `vt60[1](item_ptr + 0x60)` (`on_changed`).
fn apply_settings_mutation(mem: Memory, mutation: SettingsMutation) -> bool {
    let base = crate::fwui_hooks::title_base_addr();
    if base == 0 {
        return false;
    }
    let call_on_changed = |item_ptr: usize| -> bool {
        let Some(vt60) = (unsafe { mem.read_val::<usize>(item_ptr + ITEM_VT60_OFF) }).filter(|&p| is_canonical_ptr(p))
        else {
            return false;
        };
        let Some(on_changed) = (unsafe { mem.read_val::<usize>(vt60 + 0x08) }).filter(|&p| is_canonical_ptr(p)) else {
            return false;
        };
        // ABI verified 0x1423a3910, 0x1423a3fe0, 0x1423a4690: vt60[1](observer*) reads value at +8.
        unsafe { mem.call_win64(on_changed, &[(item_ptr + ITEM_VT60_OFF) as u64]) }.is_ok()
    };

    match mutation {
        SettingsMutation::SetBool { ptr, value } => {
            if !is_canonical_ptr(ptr) {
                return false;
            }
            (unsafe { mem.write(ptr + ITEM_VALUE_OFF, &[u8::from(value)]) }) && call_on_changed(ptr)
        }
        SettingsMutation::SetFloat { ptr, value } => {
            value.is_finite()
                && is_canonical_ptr(ptr)
                && unsafe { mem.write(ptr + ITEM_VALUE_OFF, &value.to_le_bytes()) }
                && call_on_changed(ptr)
        }
        SettingsMutation::SetU8 { ptr, value } => {
            is_canonical_ptr(ptr) && unsafe { mem.write(ptr + ITEM_VALUE_OFF, &[value]) } && call_on_changed(ptr)
        }
        SettingsMutation::SetInt { ptr, value } => {
            is_canonical_ptr(ptr)
                && unsafe { mem.write(ptr + ITEM_VALUE_OFF, &value.to_le_bytes()) }
                && call_on_changed(ptr)
        }
        SettingsMutation::SetInt64 { ptr, value } => {
            // Queued::valid checked these exact bytes against the signed or unsigned live bounds.
            is_canonical_ptr(ptr)
                && unsafe { mem.write(ptr + ITEM_VALUE_OFF, &value.to_le_bytes()) }
                && call_on_changed(ptr)
        }
        SettingsMutation::SetHashEnumIndex { ptr, idx } => {
            is_canonical_ptr(ptr)
                && unsafe { mem.write(ptr + ITEM_MIN_OFF, &idx.to_le_bytes()) }
                && call_on_changed(ptr)
        }
        SettingsMutation::TriggerPengvinAction { action_hash } => {
            if action_hash == 0 {
                return false;
            }
            let args = [&action_hash as *const u32 as u64, 0, 0x48];
            // ABI verified 0x14230bb90 & pengvin_menu/menu.rs:1740,1767: PengVIn action dispatch via TriggerFlowAction(&action_hash, 0, 0x48).
            unsafe { mem.call_win64(base + FN_TRIGGER_FLOW_ACTION_RVA, &args) }.is_ok_and(|result| result as u32 != 0)
        }
        SettingsMutation::TriggerAction { ptr } => {
            if !is_canonical_ptr(ptr) {
                return false;
            }
            call_on_changed(ptr)
        }
        SettingsMutation::RestoreFocused { vm_ptr, ptr } => {
            if !is_canonical_ptr(vm_ptr) || focused_row(mem, vm_ptr) != Some(ptr) {
                return false;
            }
            // ABI verified 0x1423a70b0: (vm: usize) -> void.
            unsafe { mem.call_win64(base + FN_SETTINGS_RESTORE_FOCUSED_RVA, &[vm_ptr as u64]) }.is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_text_splits_cleanly_at_word_boundaries() {
        let lines = wrap_text("Adjust master audio volume for ambient sound effects.", |line| line.len() <= 24);
        assert!(lines.len() >= 2);
        assert!(lines.iter().all(|l| l.len() <= 24));
        let multi = wrap_text("First line\nSecond line", |line| line.len() <= 40);
        assert_eq!(multi, vec!["First line", "Second line"]);
    }

    #[test]
    fn small_int_slider_detection_separates_ints_from_floats() {
        assert!(is_small_int_slider_raw(10));
        assert!(is_small_int_slider_raw(100));
        assert!(!is_small_int_slider_raw(0));
        assert!(!is_small_int_slider_raw(1.0_f32.to_bits()));
    }

    #[test]
    fn stock_pill_fits_top_right_of_1280x720() {
        let r = CustomSettingsMenu::stock_pill_rect(1280.0);
        assert!(r.x > 1000.0 && r.x + r.w <= 1280.0);
        assert!(r.y >= 0.0 && r.y + r.h <= 48.0);
    }

    #[test]
    fn bool_formatted_range_detects_on_off_toggles() {
        assert!(is_bool_formatted_range(FMT_BOOL_ON_OFF, 0, 1));
        assert!(!is_bool_formatted_range(FMT_BOOL_ON_OFF, 0, 3));
        assert!(!is_bool_formatted_range(0, 0, 1));
    }

    #[test]
    fn unpack_u8_setting_word_matches_engine_layout() {
        assert_eq!(unpack_u8_setting_word(0x0101_0000), (0, 0, 1, 1));
        assert_eq!(unpack_u8_setting_word(0x0101_0001), (1, 0, 1, 1));
    }

    fn int_snapshot(val: i128, min: i128, max: i128, step: i128) -> SettingsSnapshot {
        let mut item = crate::custom_pengvin::test_action(0);
        item.kind = SettingValueKind::Int { val, min, max, step };
        item.format_hash = 1;
        SettingsSnapshot {
            sections: vec![SettingsSectionInfo { title: String::new(), items: vec![item] }],
            ..Default::default()
        }
    }

    #[test]
    fn named_steppers_hide_storage_and_choices_keep_paragraphs() {
        let mut snap = int_snapshot(0, 0, 2, 1);
        let item = &mut snap.sections[0].items[0];
        item.display_value = "Free Aim".into();
        assert_eq!(inspector_metadata(item), [("Current", "Free Aim".into())]);
        item.options = vec!["Free Aim".into(), "Partial".into(), "On".into()];
        item.display_value = "0".into();
        assert_eq!(inspector_metadata(item).len(), 1);
        item.kind = SettingValueKind::HashEnum { label: "Partial".into(), idx: 1, max: 2 };
        assert_eq!(inspector_metadata(item).len(), 1);
        item.kind = SettingValueKind::IntSlider { val: 0, min: 0, max: 10, step: 1 };
        assert_eq!(inspector_metadata(item).len(), 3);
        assert_eq!(
            paragraphs("On: Always. Partial: Sometimes.\n\nOff: Never."),
            ["On: Always.", "Partial: Sometimes.", "Off: Never."]
        );
        assert_eq!(paragraphs("Élevé: Oui. Désactivé: Non."), ["Élevé: Oui.", "Désactivé: Non."]);
    }

    #[test]
    fn category_hover_and_scrollbar_keep_separate_targets() {
        assert_eq!(category_state(true, false), RailState::Parent);
        assert_eq!(category_state(false, true), RailState::Focused);
        assert_eq!(category_state(true, true), RailState::Focused);
        assert_eq!(category_state(false, false), RailState::Idle);
        assert!((6.0..=8.0).contains(&(SECTION_RULE_INSET + 3.)));
        for (w, h) in [(1280., 720.), (1920., 1080.), (2560., 1440.), (3440., 1440.)] {
            let layout = SettingsLayout::new(w, h);
            let s = layout.grid.scale;
            let list = layout.list;
            let bar = Scrollbar::new(list, s, 1200., list.h / s).unwrap();
            assert!(bar.hit.x > list.x + list.w);
            assert!(bar.track.x + bar.track.w + 12. * s <= layout.inspector.x - 14. * s);
            assert_eq!(bar.scroll_at(list.y - s), 0.);
            assert_eq!(bar.scroll_at(list.y + list.h), bar.max_scroll);
            assert!((bar.scroll_at(bar.thumb(212.).y) - 212.).abs() < 0.001);
        }
    }

    #[test]
    fn settings_columns_and_control_budgets_are_bounded() {
        for (w, h) in [(1280., 720.), (1920., 1080.), (2560., 1440.), (3440., 1440.)] {
            let SettingsLayout { grid, rail, list, inspector, stock, cycle } = SettingsLayout::new(w, h);
            let s = grid.scale;
            assert_eq!(rail, LeftRail::new(grid, h));
            let rail = rail.bounds;
            assert_eq!((rail.w, list.w, inspector.w), (224. * s, 566. * s, 298. * s));
            assert!(cycle.w >= 350. * s && cycle.x - list.x >= 300. * s);
            assert_eq!(list.x - rail.x - rail.w, 24. * s);
            assert_eq!(inspector.x - list.x - list.w, 40. * s);
            assert_eq!(inspector.x + inspector.w, w - grid.content_x);
            assert!(list.y + list.h < grid.footer(h).y && stock.y + stock.h < list.y && cycle.x + cycle.w < stock.x);
            let (label, ctrl) = row_zones(list, s);
            assert!(label.x + label.w < ctrl.x && ctrl.x + ctrl.w < list.x + list.w);
            assert!(ctrl.w >= 200. * s && label.w >= 300. * s);
        }
    }

    #[test]
    fn scaled_slider_drag_uses_the_track_and_inspection_follows_input() {
        let temp = crate::test_support::TempDir::uncreated("viui_drag");
        let root = temp.path().to_path_buf();
        let mut packs = PackManager::new(root);
        let theme = packs.active_pack().theme.resolve();
        let mut fonts = CustomFontCache::default();
        let mut ov = crate::svg_atlas::tests::test_overlay();
        for (w, h) in [(1280., 720.), (1920., 1080.), (2560., 1440.), (3440., 1440.)] {
            ov.width = w;
            ov.height = h;
            let mut menu = CustomSettingsMenu { snapshot: int_snapshot(3, 0, 100, 1), ..Default::default() };
            let item = &mut menu.snapshot.sections[0].items[0];
            item.ptr = 51;
            item.is_u8 = true;
            item.kind = SettingValueKind::IntSlider { val: 3, min: 0, max: 100, step: 1 };
            let mut second = item.clone();
            second.disabled = true;
            second.ptr = 52;
            menu.snapshot.sections[0].items.push(second);
            let layout = SettingsLayout::new(w, h);
            let s = layout.grid.scale;
            let (_, ctrl) = row_zones(layout.list, s);
            let mut draw = |menu: &mut CustomSettingsMenu, keys, p| {
                menu.render_and_interact(keys, &ov, &mut fonts, p, &mut packs, &theme, true)
            };
            let mut p = PointerFrame {
                x: ctrl.x + 5. * s,
                y: ctrl.y + 20. * s,
                left_pressed: true,
                left_down: true,
                ..Default::default()
            };
            assert_eq!(
                draw(&mut menu, MenuKeys::default(), p).mutation,
                Some(SettingsMutation::SetU8 { ptr: 51, value: 0 })
            );
            p.left_pressed = false;
            p.x = ctrl.x + ctrl.w - 59. * s;
            assert_eq!(
                draw(&mut menu, MenuKeys::default(), p).mutation,
                Some(SettingsMutation::SetU8 { ptr: 51, value: 100 })
            );
            p.left_down = false;
            p.left_released = true;
            p.y += ROW_PITCH * s;
            p.dy = 1.;
            assert!(draw(&mut menu, MenuKeys::default(), p).mutation.is_none());
            assert_eq!(menu.inspector_ptr, 52);
            assert!(menu.dragging_ptr.is_none());
            let keys = MenuKeys { right: true, ..Default::default() };
            assert_eq!(draw(&mut menu, keys, p).mutation, Some(SettingsMutation::SetU8 { ptr: 51, value: 4 }));
            assert_eq!(menu.inspector_ptr, 51);
            p = PointerFrame {
                x: layout.stock.x + 1.,
                y: layout.stock.y + 1.,
                left_pressed: true,
                ..Default::default()
            };
            assert!(draw(&mut menu, MenuKeys::default(), p).toggle_custom_mode);
        }
    }

    #[test]
    fn wheel_only_edits_a_pointed_control_with_shift_and_drag_release_keeps_its_last_target() {
        let temp = crate::test_support::TempDir::uncreated("viui_wave2_control");
        let root = temp.path().to_path_buf();
        let mut packs = PackManager::new(root);
        let theme = packs.active_pack().theme.resolve();
        let mut fonts = CustomFontCache::default();
        let ov = crate::svg_atlas::tests::test_overlay();
        let layout = SettingsLayout::new(ov.width, ov.height);
        let s = layout.grid.scale;
        let (_, ctrl) = row_zones(layout.list, s);
        let mut snap = int_snapshot(10, 0, 100, 5);
        let mut row = snap.sections[0].items[0].clone();
        row.kind = SettingValueKind::IntSlider { val: 10, min: 0, max: 100, step: 5 };
        snap.sections[0].items = (1..=15)
            .map(|i| {
                let mut item = row.clone();
                item.ptr = i;
                item.native.title = i as u32;
                item
            })
            .collect();
        let mut menu = CustomSettingsMenu::default();
        menu.refresh(snap, 1);
        let mut draw = |menu: &mut CustomSettingsMenu, pointer| {
            menu.render_and_interact(Default::default(), &ov, &mut fonts, pointer, &mut packs, &theme, true)
        };
        let mut p = PointerFrame { x: ctrl.x + 7. * s, y: ctrl.y + 20. * s, wheel: -1, ..Default::default() };
        assert_eq!(draw(&mut menu, p).mutation, None);
        assert_eq!(menu.scroll_units, ROW_PITCH);
        let info = menu.diagnostics(true);
        assert_eq!(info["scroll_units"], serde_json::json!(ROW_PITCH));
        assert!(info["max_scroll"].as_f64().unwrap() > 0.);
        assert_eq!(info["viewport"], serde_json::json!(layout.list.h / s));
        let list = layout.list;
        assert_eq!(info["list_rect"], serde_json::json!([list.x, list.y, list.w, list.h]));
        assert_eq!(info["interactive"], true);
        assert_eq!(info["window_focused"], true);
        assert_eq!(info["dragging"], false);
        assert_eq!(menu.diagnostics(false)["window_focused"], false);
        assert_eq!(menu.diagnostics(false)["interactive"], false);
        menu.modifiers(false, false, true);
        assert_eq!(draw(&mut menu, p).mutation, Some(SettingsMutation::SetInt { ptr: 2, value: 5 }));
        assert_eq!(menu.scroll_units, ROW_PITCH);
        p.x = layout.list.x + 20. * s;
        assert_eq!(draw(&mut menu, p).mutation, None);
        assert_eq!(menu.scroll_units, ROW_PITCH * 2.);
        p.wheel = 0;
        p.x = ctrl.x + ctrl.w - 6. * s;
        p.left_pressed = true;
        p.left_down = true;
        assert_eq!(draw(&mut menu, p).text, Some(TextRequest::Numeric(3)));
        p.x = ctrl.x + 5. * s;
        assert_eq!(draw(&mut menu, p).mutation, Some(SettingsMutation::SetInt { ptr: 3, value: 0 }));
        assert_eq!(menu.diagnostics(true)["dragging"], true);
        p.left_pressed = false;
        p.left_down = false;
        p.left_released = true;
        p.x = ctrl.x + ctrl.w;
        assert_eq!(draw(&mut menu, p).mutation, Some(SettingsMutation::SetInt { ptr: 3, value: 100 }));
        assert!(menu.dragging_ptr.is_none());
        assert_eq!(menu.diagnostics(true)["dragging"], false);
        menu.clear_snapshot();
        assert_eq!(menu.diagnostics(true)["list_rect"], serde_json::Value::Null);
    }

    #[test]
    fn section_click_filter_rebuild_and_revert_keep_the_intended_row() {
        let temp = crate::test_support::TempDir::uncreated("viui_wave2_sections");
        let root = temp.path().to_path_buf();
        let mut packs = PackManager::new(root);
        let theme = packs.active_pack().theme.resolve();
        let mut fonts = CustomFontCache::default();
        let ov = crate::svg_atlas::tests::test_overlay();
        let layout = SettingsLayout::new(ov.width, ov.height);
        let s = layout.grid.scale;
        let mut snap = int_snapshot(4, 0, 20, 1);
        let mut first = snap.sections[0].items[0].clone();
        first.ptr = 51;
        first.native.title = 100;
        first.title = "Quiet".into();
        first.display_value = "4".into();
        let mut second = first.clone();
        second.ptr = 52;
        second.title = "Volume".into();
        second.native.title = 101;
        snap.sections = vec![
            SettingsSectionInfo { title: "First".into(), items: vec![first] },
            SettingsSectionInfo { title: "Second".into(), items: vec![second] },
        ];
        let mut menu = CustomSettingsMenu::default();
        menu.refresh(snap.clone(), 1);
        let mut draw = |menu: &mut CustomSettingsMenu, pointer| {
            menu.render_and_interact(Default::default(), &ov, &mut fonts, pointer, &mut packs, &theme, true)
        };
        draw(
            &mut menu,
            PointerFrame {
                x: layout.list.x + layout.list.w * 0.75,
                y: layout.inspector.y + 10. * s,
                left_pressed: true,
                ..Default::default()
            },
        );
        assert_eq!(menu.selected_item_ptr, 52);
        menu.begin_text(TextRequest::Search);
        menu.typed("vol");
        snap.sections[1].items[0].ptr = 201;
        snap.optimistic_apply(SettingsMutation::SetInt { ptr: 201, value: 12 });
        menu.refresh(snap, 1);
        draw(&mut menu, Default::default());
        assert_eq!((menu.selected_item_ptr, menu.inspector_ptr), (201, 201));
        assert_eq!(menu.session.count(), 1);
        let (label, _) = row_zones(layout.list, s);
        let p = PointerFrame {
            x: label.x + label.w - 15. * s,
            y: layout.list.y + (SECTION_H + 18.) * s,
            left_pressed: true,
            ..Default::default()
        };
        assert_eq!(draw(&mut menu, p).mutation, Some(SettingsMutation::SetInt { ptr: 201, value: 4 }));
        menu.begin_text(TextRequest::Close);
        let p = PointerFrame {
            x: layout.list.x + layout.list.w - 24. * s,
            y: layout.list.y + layout.list.h + 20. * s,
            left_pressed: true,
            ..Default::default()
        };
        draw(&mut menu, p);
        assert_eq!(menu.revert_step(), Some(RevertStep::Write(SettingsMutation::SetInt { ptr: 201, value: 4 })));
    }

    #[test]
    fn inspector_and_toggle_prefer_the_same_native_label() {
        let mut row = crate::custom_pengvin::test_action(0);
        row.kind = SettingValueKind::Bool(false);
        row.display_value = "Off".into();
        row.live_value = "Free Aim".into();
        assert_eq!(value_text(&row), "Free Aim");
        assert_eq!(inspector_metadata(&row), [("Current", "Free Aim".to_owned())]);
    }

    #[test]
    fn settings_footer_back_is_only_a_keyboard_hint() {
        let temp = crate::test_support::TempDir::uncreated("viui_back_hint");
        let root = temp.path().to_path_buf();
        let mut packs = PackManager::new(root);
        let theme = packs.active_pack().theme.resolve();
        let mut fonts = CustomFontCache::default();
        let ov = crate::svg_atlas::tests::test_overlay();
        let mut menu = CustomSettingsMenu { snapshot: int_snapshot(3, 0, 8, 1), ..Default::default() };
        let layout = SettingsLayout::new(ov.width, ov.height);
        let footer = layout.grid.dismissal(ov.height);
        let mut click = |x, y| {
            let p = PointerFrame { x, y, left_pressed: true, left_down: true, ..Default::default() };
            menu.render_and_interact(MenuKeys::default(), &ov, &mut fonts, p, &mut packs, &theme, true)
        };
        let hint = click(footer.x + 12., footer.y + footer.h * 0.5);
        assert!(hint.mutation.is_none() && !hint.toggle_custom_mode && !hint.pack_changed && hint.select_tab.is_none());
        assert!(click(layout.stock.x + 1., layout.stock.y + 1.).toggle_custom_mode);
        assert!(click(layout.cycle.x + 1., layout.cycle.y + 1.).pack_changed);
    }

    #[test]
    fn disabled_inspector_keeps_scroll_without_taking_edit_focus() {
        let temp = crate::test_support::TempDir::uncreated("viui_inspect");
        let root = temp.path().to_path_buf();
        let mut packs = PackManager::new(root);
        let theme = packs.active_pack().theme.resolve();
        let mut fonts = CustomFontCache::default();
        let ov = crate::svg_atlas::tests::test_overlay();
        let mut menu = CustomSettingsMenu { snapshot: int_snapshot(3, 0, 8, 1), ..Default::default() };
        let items = &mut menu.snapshot.sections[0].items;
        items[0].ptr = 51;
        let mut blocked = items[0].clone();
        blocked.ptr = 52;
        blocked.disabled = true;
        blocked.disabled_reason = "Unavailable until enabled.\n".repeat(40);
        items.push(blocked);
        let SettingsLayout { list, inspector, .. } = SettingsLayout::new(ov.width, ov.height);
        let mut move_to = |x, wheel| {
            let p = PointerFrame { x, y: list.y + ROW_PITCH + 12., dx: 1., wheel, ..Default::default() };
            let out = menu.render_and_interact(MenuKeys::default(), &ov, &mut fonts, p, &mut packs, &theme, true);
            assert!(out.mutation.is_none());
            assert_eq!(menu.selected_item_ptr, 51);
            (menu.inspector_ptr, menu.inspector_scroll)
        };
        assert_eq!(move_to(list.x + 12., 0), (52, 0.));
        assert_eq!(move_to(inspector.x - 4., 0), (52, 0.));
        assert_eq!(move_to(inspector.x + 4., -1), (52, 42.));
        assert_eq!(move_to(inspector.x + 12., 0), (52, 42.));
        assert_eq!(move_to(inspector.x + inspector.w + 4., 0), (51, 0.));
    }

    #[test]
    fn inspector_prioritizes_active_input_and_preserves_range_and_disabled_reason() {
        let mut snap = int_snapshot(3, 0, 8, 2);
        let first = &mut snap.sections[0].items[0];
        first.ptr = 51;
        first.display_value = "3".into();
        let mut blocked = first.clone();
        blocked.ptr = 52;
        blocked.disabled = true;
        blocked.disabled_reason = "Locked".into();
        snap.sections[0].items.push(blocked);
        let hover = Some(&snap.sections[0].items[1]);
        let focused = inspected_item(snap.items(), 51, hover, false).unwrap();
        assert_eq!(focused.ptr, 51);
        assert_eq!(
            inspector_metadata(focused),
            vec![("Current", "3".into()), ("Range", "0 – 8".into()), ("Step", "2".into())]
        );
        assert_eq!(inspected_item(snap.items(), 51, hover, true).unwrap().disabled_reason, "Locked");
        assert_eq!(inspected_item(snap.items(), 51, None, true).unwrap().ptr, 51);
    }

    #[test]
    fn optimistic_settings_updates_tab_and_values_before_native_poll() {
        let mut snap = int_snapshot(2, 0, 10, 1);
        snap.tabs = vec![
            SettingsTabInfo { index: 0, selected: true, label: "A".into(), ..Default::default() },
            SettingsTabInfo { index: 1, selected: false, label: "B".into(), ..Default::default() },
        ];
        snap.optimistic_select_tab(1);
        assert_eq!(snap.active_tab, 1);
        assert!(!snap.tabs[0].selected && snap.tabs[1].selected);
        let ptr = snap.sections[0].items[0].ptr;
        snap.optimistic_apply(SettingsMutation::SetInt { ptr, value: 7 });
        assert_eq!(snap.sections[0].items[0].kind, SettingValueKind::Int { val: 7, min: 0, max: 10, step: 1 });
        assert_eq!(snap.sections[0].items[0].display_value, "7");
        snap.sections[0].items[0].kind = SettingValueKind::Bool(false);
        snap.optimistic_apply(SettingsMutation::SetBool { ptr, value: true });
        assert_eq!(snap.sections[0].items[0].kind, SettingValueKind::Bool(true));
        assert_eq!(snap.sections[0].items[0].display_value, "On");
    }

    #[test]
    fn tab_metadata_uses_vm_fields_even_with_identical_counts() {
        for (id, layout, expected_fallback) in [
            (0x5056_1007u32, 0xe4df_46d5u32, "Mods"),
            (0x1b24_3adf, 0x2368_3a0d, "Controls"),
            (0x8555_6c49, 0, "Controller"),
            (0xbd09_c566, 0, "Gameplay"),
            (0x8cb1_18f1, 0, "Display"),
            (0xe1fa_e40b, 0, "UI"),
            (0xb2a8_1841, 0, "Camera"),
            (0xb866_13ff, 0, "Audio"),
            (0x5926_d505, 0, "Accessibility"),
        ] {
            let mut bytes = [0u8; 17];
            for (dst, key) in bytes.chunks_exact_mut(4).zip([id, 12, 34, layout]) {
                dst.copy_from_slice(&key.to_le_bytes());
            }
            bytes[16] = 1;
            let mut tab = SettingsTabInfo::decode(5, &bytes);
            bytes.fill(0);
            tab.localize(false, |key| (key == 12).then(|| "Anzeige".into()));
            assert_eq!((tab.index, tab.id, tab.title_key, tab.secondary_key), (5, id, 12, 34));
            assert_eq!((tab.layout_key, tab.selected, tab.label.as_str()), (layout, true, "Anzeige"));
            bytes[0..4].copy_from_slice(&id.to_le_bytes());
            bytes[4] = 12;
            let mut tab = SettingsTabInfo::decode(5, &bytes);
            tab.localize(false, |_| None);
            assert_eq!((tab.selected, tab.label.as_str()), (false, expected_fallback));
            assert!(!tab.label.starts_with("0x") && !tab.label.starts_with("0X"));
        }
    }

    #[test]
    fn localization_cannot_change_later_tabs_in_the_same_snapshot() {
        let mut source = [[0u8; 17]; 2];
        source[1][0] = 7;
        source[1][4] = 8;
        source[1][8] = 9;
        source[1][12] = 10;
        source[1][16] = 1;
        let mut tabs = [SettingsTabInfo::decode(0, &source[0]), SettingsTabInfo::decode(1, &source[1])];
        for tab in &mut tabs {
            tab.localize(false, |key| {
                source[1].fill(0);
                Some(key.to_string())
            });
        }
        let tab = &tabs[1];
        assert_eq!((tab.id, tab.title_key, tab.secondary_key, tab.layout_key), (7, 8, 9, 10));
        assert!(tab.selected);
        assert_eq!(tab.label, "8");
    }

    #[test]
    fn tabs_wrap_and_aliases_are_settings_only() {
        use crate::host::input::{VK_E, VK_Q};
        for pengvin in [false, true] {
            assert_eq!(tab_step(VK_E, pengvin, 2, 3), Some(0));
            assert_eq!(tab_step(VK_Q, pengvin, 0, 3), Some(2));
            assert_eq!(tab_step(0x5A, pengvin, 0, 3), (!pengvin).then_some(2));
            assert_eq!(tab_step(0x43, pengvin, 0, 3), (!pengvin).then_some(1));
            assert_eq!(tab_step(VK_E, pengvin, 0, 0), None);
        }
    }

    #[test]
    fn keyboard_skips_disabled_rows_scrolls_and_steps() {
        let mut snap = int_snapshot(3, 0, 8, 2);
        let mut first = snap.sections[0].items[0].clone();
        first.ptr = 1;
        let mut disabled = first.clone();
        disabled.ptr = 2;
        disabled.disabled = true;
        let mut last = first.clone();
        last.ptr = 3;
        last.kind = SettingValueKind::Bool(false);
        snap.sections[0].items = vec![first, disabled, last];
        for pengvin in [false, true] {
            let (mut selected, mut scroll) = (1, 0.);
            let session = Session::default();
            let view = Projection::new(&snap, &session, "");
            let mut press = |keys| {
                let (index, _) = keyboard_row(&view, keys, selected, None, &mut scroll, 50., true);
                let item = view.rows[index?].item?;
                selected = item.ptr;
                step_item(item, keys, pengvin)
            };
            assert_eq!(
                press(MenuKeys { right: true, ..Default::default() }),
                Some(SettingsMutation::SetInt { ptr: 1, value: 5 })
            );
            press(MenuKeys { down: true, ..Default::default() });
            assert_eq!(
                press(MenuKeys { enter: true, ..Default::default() }),
                Some(SettingsMutation::SetBool { ptr: 3, value: true })
            );
            assert!(scroll >= 100.);
        }
    }

    #[test]
    fn keyboard_steps_sliders_wraps_enums_and_dispatches_host_actions() {
        let mut snap = int_snapshot(0, 0, 10, 1);
        let mut selected = 0;
        let mut scroll = 0.;
        let mut press = |kind, keys| {
            let item = &mut snap.sections[0].items[0];
            item.ptr = 17;
            item.action_hash = 42;
            item.kind = kind;
            let session = Session::default();
            let view = Projection::new(&snap, &session, "");
            let (index, _) = keyboard_row(&view, keys, selected, None, &mut scroll, 100., true);
            let item = view.rows[index?].item?;
            selected = item.ptr;
            step_item(item, keys, true)
        };
        let left = MenuKeys { left: true, ..Default::default() };
        assert_eq!(
            press(SettingValueKind::Float { val: 0.5, min: 0., max: 1., step: 0.25 }, left),
            Some(SettingsMutation::SetFloat { ptr: 17, value: 0.25 })
        );
        assert_eq!(
            press(SettingValueKind::HashEnum { label: String::new(), idx: 0, max: 7 }, left),
            Some(SettingsMutation::SetHashEnumIndex { ptr: 17, idx: 7 })
        );
        assert_eq!(
            press(SettingValueKind::Action, MenuKeys { enter: true, ..Default::default() }),
            Some(SettingsMutation::TriggerPengvinAction { action_hash: 42 })
        );
    }

    #[test]
    fn integer_choices_include_the_last_of_256_stepped_labels() {
        let mut snap = int_snapshot(761, -4, 761, 3);
        SettingsOptionCache::default().enrich(&mut snap, 1, &HashMap::new(), |_, v| Some(v.to_string()));
        let item = &snap.sections[0].items[0];
        assert_eq!((item.option_count, item.selected_option), (256, 255));
        assert_eq!(item.options.len(), 256);
        assert_eq!(item.options[0], "-4");
        assert_eq!(item.options[255], "761");
    }

    #[test]
    fn blank_or_partial_options_keep_a_numeric_stepper() {
        for (val, max) in [(42, 63), (0, 0), (999, 1000)] {
            let mut snap = int_snapshot(val, 0, max, 1);
            SettingsOptionCache::default().enrich(&mut snap, 1, &HashMap::new(), |_, v| {
                Some(if i128::from(v) == val { "  ".into() } else { v.to_string() })
            });
            let item = &snap.sections[0].items[0];
            assert_eq!(item.display_value, val.to_string());
            assert!(item.options.is_empty());
            assert_eq!(item.kind, SettingValueKind::Int { val, min: 0, max, step: 1 });
            if max > 255 {
                assert_eq!(item.option_count, 0);
            }
        }
    }

    #[test]
    fn large_hash_enum_never_displays_the_twelfth_label_for_later_choices() {
        for max in [13, MAX_CHOICES as i32] {
            let mut snap = int_snapshot(0, 0, max.into(), 1);
            let mut cache = SettingsOptionCache::default();
            for idx in 0..=13 {
                let label = format!("Choice {idx}");
                snap.sections[0].items[0].kind = SettingValueKind::HashEnum { label: label.clone(), idx, max };
                cache.enrich(&mut snap, 1, &HashMap::new(), |_, _| unreachable!());
                let item = &snap.sections[0].items[0];
                assert_eq!(crate::custom_pengvin::value_label(item), label);
                if idx < max {
                    assert!(item.options.is_empty());
                } else {
                    assert_eq!((item.options.len(), item.selected_option), (14, 13));
                }
            }
        }
    }

    #[test]
    fn native_hash_enum_preserves_localized_options_and_index() {
        let mut snap = int_snapshot(0, 0, 1, 1);
        let mut cache = SettingsOptionCache::default();
        for (idx, label) in [(0, "A"), (1, "B")] {
            snap.sections[0].items[0].kind = SettingValueKind::HashEnum { label: label.into(), idx, max: 1 };
            cache.enrich(&mut snap, 1, &HashMap::new(), |_, _| unreachable!());
        }
        let item = &snap.sections[0].items[0];
        assert_eq!(item.options, ["A", "B"]);
        assert_eq!((item.option_count, item.selected_option), (2, 1));
    }

    #[test]
    fn enumerate_int_options_handles_ranges_steps_and_cap() {
        assert_eq!(enumerate_int_options(0, 2, 1, 1, 32), (vec![0, 1, 2], 1));
        assert_eq!(enumerate_int_options(0, 10, 1, 0, 32), ((0..=10).collect::<Vec<_>>(), 0));
        assert_eq!(enumerate_int_options(1, 4, 1, 3, 32), (vec![1, 2, 3, 4], 2));
        assert_eq!(enumerate_int_options(0, 6, 2, 4, 32), (vec![0, 2, 4, 6], 2));
        assert_eq!(enumerate_int_options(0, 100, 1, 50, 32).0.len(), 32);
        assert_eq!(enumerate_int_options(0, 100, 1, 50, 32).1, 31);
    }
}
