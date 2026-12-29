//! 100% custom GPU-rendered Settings menu bound directly to `SettingsVM`.
//!
//! Reads tabs, sections, and item headers on the script `tick()` thread only (never detours
//! `0x239D470`), renders a clean 3-zone layout (top bar, left category rail, scrollable
//! section list, right description inspector), and dispatches mutations safely back on `tick()`.

#![allow(unsafe_code)]

use std::collections::{HashMap, HashSet};

use pengvin_mod::hooks::Memory;
use pengvin_mod::overlay::Overlay;

use crate::fwui_hooks::{
    ConverterInput, format_via_ui_converter, is_canonical_ptr, lookup_ui_converter,
    resolve_localized_text, settings_tab_count,
};
use crate::input::PointerFrame;
use crate::luau_runtime::MenuKeys;
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell, draw_slider};
use crate::theme::{PackManager, ResolvedTheme};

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
// ABI verified 0x1423a70b0: (vm: usize) -> void; restores defaults for the active Settings tab.
const FN_SETTINGS_RESTORE_TAB_RVA: usize = 0x023A_70B0;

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
        const PENGVIN_LABELS: [&str; 6] = [
            "General",
            "Display",
            "Graphics",
            "Input",
            "Overlays",
            "Mods",
        ];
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
    label
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Tab {}", index + 1))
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
            opt.map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty() && !s.starts_with("0x") && !s.starts_with("0X"))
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
    IntSlider { val: i32, min: i32, max: i32, step: i32 },
    Int { val: i32, min: i32, max: i32, step: i32 },
    HashEnum { label: String, idx: i32, max: i32 },
    Action,
    Preview,
    Unknown(u32),
}

#[derive(Clone, Debug)]
pub struct SettingItemInfo {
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
                    (SettingsMutation::SetU8 { value, .. }, SettingValueKind::Int { val, min, max, .. } | SettingValueKind::IntSlider { val, min, max, .. }) => {
                        *val = i32::from(value).clamp(*min, (*max).max(*min));
                        item.display_value = val.to_string();
                    }
                    (SettingsMutation::SetInt { value, .. }, SettingValueKind::Int { val, min, max, .. } | SettingValueKind::IntSlider { val, min, max, .. }) => {
                        *val = value.clamp(*min, (*max).max(*min));
                        item.display_value = val.to_string();
                    }
                    (SettingsMutation::SetInt64 { value, .. }, SettingValueKind::Int { val, min, max, .. } | SettingValueKind::IntSlider { val, min, max, .. }) => {
                        let clamped = value.clamp(i64::from(*min), i64::from((*max).max(*min))) as i32;
                        *val = clamped;
                        item.display_value = clamped.to_string();
                    }
                    (SettingsMutation::SetHashEnumIndex { idx, .. }, SettingValueKind::HashEnum { label, idx: cur, max }) => {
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
    RestoreTab { vm_ptr: usize },
}

#[derive(Clone, Debug, Default)]
pub struct CustomSettingsOutput {
    pub select_tab: Option<usize>,
    pub back_to_pause: bool,
    pub toggle_custom_mode: bool,
    pub pack_changed: bool,
    pub mutation: Option<SettingsMutation>,
}

pub(crate) fn tab_step(vk: u8, pengvin: bool, cur: usize, n: usize) -> Option<usize> {
    use pengvin_mod::input::{VK_E, VK_Q};
    if n == 0 || (pengvin && matches!(vk, 0x5A | 0x43)) { return None; }
    match vk {
        VK_Q | 0x5A => Some((cur + n - 1) % n),
        VK_E | 0x43 => Some((cur + 1) % n),
        _ => None,
    }
}

pub(crate) fn keyboard_row(
    snap: &SettingsSnapshot, keys: MenuKeys, selected: &mut usize,
    scroll: &mut f32, viewport: f32, pengvin: bool,
) -> Option<SettingsMutation> {
    use SettingValueKind::*;
    if !(keys.up || keys.down || keys.left || keys.right || keys.enter) { return None; }
    let (header, pitch, gap) = if pengvin { (28., 52., 0.) } else { (26., 50., 6.) };
    let mut rows = Vec::new();
    let mut y = 0.0_f32;
    for sec in &snap.sections {
        if !sec.title.is_empty() { y += header; }
        for item in &sec.items {
            if !item.disabled && item.state == 0 && !matches!(item.kind, Preview | Unknown(_)) {
                rows.push((item, y));
            }
            y += pitch;
        }
        y += gap;
    }
    let stale_focus = *selected != 0;
    let current = rows.iter().position(|(item, _)| item.ptr == *selected);
    let index = match current {
        None if keys.up => rows.len().saturating_sub(1),
        None => 0,
        Some(i) if keys.up => i.saturating_sub(1),
        Some(i) if keys.down => (i + 1).min(rows.len() - 1),
        Some(i) => i,
    };
    let &(item, top) = rows.get(index)?;
    let ptr = item.ptr;
    *selected = ptr;
    *scroll = scroll.min(top).max(top + pitch - viewport);
    // Never activate a replacement row if a live refresh removed the focused item.
    if keys.up || keys.down || (current.is_none() && stale_focus) { return None; }
    let dir = if keys.left { -1 } else { 1 };
    Some(match item.kind {
        Bool(on) => SettingsMutation::SetBool { ptr, value: !on },
        Action if keys.enter && pengvin => return crate::custom_pengvin::action_mutation_for_item(item),
        Action if keys.enter => SettingsMutation::TriggerAction { ptr },
        Float { val, min, max, step } if min <= max => SettingsMutation::SetFloat {
            ptr, value: (val + dir as f32 * step).clamp(min, max),
        },
        Int { val, min, max, step } | IntSlider { val, min, max, step } if min <= max =>
            crate::custom_pengvin::int_mutation(item, val.saturating_add(dir * step.max(1)).clamp(min, max)),
        HashEnum { idx, max, .. } if max > 0 => SettingsMutation::SetHashEnumIndex {
            ptr, idx: if dir < 0 && idx <= 0 { max } else if dir > 0 && idx >= max { 0 } else { idx + dir },
        },
        _ => return None,
    })
}

pub struct CustomSettingsMenu {
    tab: Option<usize>,
    pub enabled: bool,
    pub snapshot: SettingsSnapshot,
    scroll_px: f32,
    selected_item_ptr: usize,
    dragging_ptr: Option<usize>,
    last_sent_float: Option<(usize, f32)>,
}

impl Default for CustomSettingsMenu {
    fn default() -> Self {
        Self {
            tab: None,
            enabled: true,
            snapshot: SettingsSnapshot::default(),
            scroll_px: 0.0,
            selected_item_ptr: 0,
            dragging_ptr: None,
            last_sent_float: None,
        }
    }
}

impl CustomSettingsMenu {
    pub fn clear_snapshot(&mut self) {
        self.tab = None;
        self.snapshot = SettingsSnapshot::default();
        self.scroll_px = 0.0;
        self.selected_item_ptr = 0;
        self.dragging_ptr = None;
        self.last_sent_float = None;
    }

    /// Tiny unobtrusive pill shown in the top-right corner when in Stock fallback mode.
    pub fn stock_pill_rect(screen_w: f32) -> Rect {
        let sw = screen_w.max(640.0);
        Rect::new(sw - 148.0, 10.0, 134.0, 28.0)
    }

    /// Exact screen-space rect of the `Back` button in the custom Settings top bar.
    pub fn back_button_rect(screen_w: f32) -> Rect {
        let sw = screen_w.max(640.0);
        let margin_x = (sw * 0.032).clamp(18.0, 48.0);
        let content_w = sw - margin_x * 2.0;
        Rect::new(margin_x + content_w - 94.0, 53.0, 82.0, 30.0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_stock_pill(
        &mut self,
        surface: &Overlay,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        interactive: bool,
    ) -> CustomSettingsOutput {
        let mut out = CustomSettingsOutput::default();
        let r = Self::stock_pill_rect(surface.width);
        let hov = interactive && r.contains(pointer.x, pointer.y);
        draw_button(surface, r, "VIUI Settings", true, hov, true, theme);
        if interactive && pointer.left_pressed && hov {
            out.toggle_custom_mode = true;
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_and_interact(
        &mut self,
        keys: MenuKeys,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        packs: &mut PackManager,
        theme: &ResolvedTheme,
        interactive: bool,
    ) -> CustomSettingsOutput {
        let mut out = CustomSettingsOutput::default();
        if pointer.left_released {
            self.dragging_ptr = None;
            self.last_sent_float = None;
        }

        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);

        // Full-screen translucent frosted backdrop hiding the game behind the custom Settings UI.
        surface.rect(
            0.0,
            0.0,
            sw,
            sh,
            theme.surface_bg.with_alpha(0.95).to_array(),
            0.0,
        );
        let wash = [
            theme.accent.with_alpha(0.14).to_array(),
            theme.accent.with_alpha(0.04).to_array(),
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ];
        surface.rect_gradient(0.0, 0.0, sw, sh, &wash);

        let margin_x = (sw * 0.032).clamp(18.0, 48.0);
        let top_y = 42.0_f32;
        let top_h = 52.0_f32;
        let content_w = sw - margin_x * 2.0;

        // 1. TOP BAR: Title | Active pack | Theme | Stock UI | Back.
        let top_r = Rect::new(margin_x, top_y, content_w, top_h);
        surface.rect(
            top_r.x,
            top_r.y,
            top_r.w,
            top_r.h,
            theme.surface_bg.with_alpha(0.95).to_array(),
            10.0,
        );
        surface.outline(
            top_r.x,
            top_r.y,
            top_r.w,
            top_r.h,
            theme.surface_border.to_array(),
            10.0,
            1.2,
        );
        surface.rect(
            top_r.x + 12.0,
            top_r.y + 1.0,
            (top_r.w - 24.0).max(0.0),
            2.2,
            theme.accent.to_array(),
            1.1,
        );

        let active_tab_label = self
            .snapshot
            .tabs
            .get(self.snapshot.active_tab)
            .map(|t| t.label.as_str())
            .unwrap_or("Settings");
        fonts.draw_heading(
            surface,
            top_r.x + 18.0,
            top_r.y + 16.0,
            "SETTINGS",
            19.0,
            theme.accent,
        );
        surface.text(
            top_r.x + 132.0,
            top_r.y + 20.0,
            &format!(
                "/  {active_tab_label}  ({} items)",
                self.snapshot.total_items()
            ),
            0.78,
            theme.text_muted.to_array(),
            0,
        );

        let btn_h = 30.0_f32;
        let btn_y = top_r.y + 11.0;
        let back_r = Self::back_button_rect(sw);
        let stock_r = Rect::new(back_r.x - 104.0, btn_y, 96.0, btn_h);
        let theme_r = Rect::new(stock_r.x - 96.0, btn_y, 88.0, btn_h);

        let back_hov = interactive && back_r.contains(pointer.x, pointer.y);
        let stock_hov = interactive && stock_r.contains(pointer.x, pointer.y);
        let theme_hov = interactive && theme_r.contains(pointer.x, pointer.y);

        draw_button(surface, theme_r, "Theme", false, theme_hov, true, theme);
        draw_button(surface, stock_r, "Stock UI", false, stock_hov, true, theme);
        draw_button(surface, back_r, "Back", false, back_hov, true, theme);

        if interactive && pointer.left_pressed {
            if back_hov {
                out.back_to_pause = true;
            } else if stock_hov {
                out.toggle_custom_mode = true;
            } else if theme_hov && packs.select_next_pack() {
                out.pack_changed = true;
            }
        }

        // 2. 3-ZONE BODY: Left category rail | Center scrollable list | Right inspector.
        let body_y = top_r.y + top_r.h + 14.0;
        let body_h = (sh - body_y - 24.0).max(260.0);
        let gap = 14.0_f32;
        let rail_w = (content_w * 0.17).clamp(160.0, 210.0);
        let insp_w = (content_w * 0.24).clamp(210.0, 290.0);
        let list_w = (content_w - rail_w - insp_w - gap * 2.0).max(320.0);

        let rail_r = Rect::new(margin_x, body_y, rail_w, body_h);
        let list_r = Rect::new(rail_r.x + rail_r.w + gap, body_y, list_w, body_h);
        let insp_r = Rect::new(list_r.x + list_r.w + gap, body_y, insp_w, body_h);

        if self.tab != Some(self.snapshot.active_tab) {
            self.tab = Some(self.snapshot.active_tab);
            self.selected_item_ptr = 0;
            self.scroll_px = 0.;
            self.dragging_ptr = None;
        }
        // Left Category Rail.
        draw_panel_shell(surface, fonts, rail_r, "TABS", "[Q] [E]", theme);
        let mut cy = rail_r.y + 46.0;
        let row_x = rail_r.x + 10.0;
        let row_w = rail_r.w - 20.0;
        let tab_h = 34.0_f32;
        let tab_gap = 6.0_f32;
        let visible = ((rail_r.h - 50.) / (tab_h + tab_gap)).max(1.) as usize;
        let first = (self.snapshot.active_tab + 1).saturating_sub(visible);
        for tab in self.snapshot.tabs.iter().skip(first) {
            if cy + tab_h > rail_r.y + rail_r.h - 10.0 {
                break;
            }
            let r = Rect::new(row_x, cy, row_w, tab_h);
            let active = tab.selected;
            let hov = interactive && r.contains(pointer.x, pointer.y);
            draw_button(surface, r, &tab.label, active, hov, true, theme);
            if interactive && pointer.left_pressed && hov && !active {
                self.scroll_px = 0.0;
                self.selected_item_ptr = 0;
                out.select_tab = Some(tab.index);
            }
            cy += tab_h + tab_gap;
        }

        // Center Scrollable Sections / Items.
        draw_panel_shell(
            surface,
            fonts,
            list_r,
            active_tab_label,
            &packs.active_pack().manifest.name,
            theme,
        );
        let inner_x = list_r.x + 14.0;
        let inner_w = list_r.w - 28.0;
        let inner_top = list_r.y + 46.0;
        let inner_bottom = list_r.y + list_r.h - 14.0;
        let inner_h = (inner_bottom - inner_top).max(80.0);

        let sec_hdr_h = 26.0_f32;
        let item_row_h = 44.0_f32;
        let item_gap = 6.0_f32;

        // Compute total content height for clean scroll clamping.
        let mut total_h = 0.0_f32;
        for sec in &self.snapshot.sections {
            if !sec.title.is_empty() {
                total_h += sec_hdr_h;
            }
            total_h += sec.items.len() as f32 * (item_row_h + item_gap) + 6.0;
        }
        let max_scroll = (total_h - inner_h).max(0.0);
        if interactive && list_r.contains(pointer.x, pointer.y) && pointer.wheel != 0 {
            self.scroll_px -= pointer.wheel as f32 * 48.0;
        }
        if interactive {
            out.mutation = keyboard_row(&self.snapshot, keys, &mut self.selected_item_ptr,
                &mut self.scroll_px, inner_h, false);
        }
        self.scroll_px = self.scroll_px.clamp(0.0, max_scroll);

        let mut inspected_item: Option<&SettingItemInfo> = None;

        if self.snapshot.total_items() == 0 {
            // Fallback card for tabs without list rows (e.g. Controller diagram view).
            let card_h = 128.0_f32;
            let card = Rect::new(
                inner_x + 12.0,
                inner_top + (inner_h - card_h) * 0.35,
                (inner_w - 24.0).max(200.0),
                card_h,
            );
            surface.rect(
                card.x,
                card.y,
                card.w,
                card.h,
                theme.surface_alt.with_alpha(0.75).to_array(),
                10.0,
            );
            surface.outline(
                card.x,
                card.y,
                card.w,
                card.h,
                theme.surface_border.to_array(),
                10.0,
                1.0,
            );
            surface.text(
                card.x + card.w * 0.5,
                card.y + 30.0,
                "This tab uses a custom stock view or has no editable rows.",
                0.80,
                theme.text_primary.to_array(),
                1,
            );
            let fb_r = Rect::new(card.x + card.w * 0.5 - 92.0, card.y + 66.0, 184.0, 34.0);
            let fb_hov = interactive && fb_r.contains(pointer.x, pointer.y);
            draw_button(
                surface,
                fb_r,
                "Open in Stock UI",
                true,
                fb_hov,
                true,
                theme,
            );
            if interactive && pointer.left_pressed && fb_hov {
                out.toggle_custom_mode = true;
            }
        } else {
            let mut y = inner_top - self.scroll_px;
            for sec in &self.snapshot.sections {
                if !sec.title.is_empty() {
                    if y + sec_hdr_h >= inner_top && y <= inner_bottom - 14.0 {
                        surface.text(
                            inner_x + 4.0,
                            y + 6.0,
                            &sec.title.to_uppercase(),
                            0.72,
                            theme.accent.to_array(),
                            0,
                        );
                    }
                    y += sec_hdr_h;
                }
                for item in &sec.items {
                    if y + item_row_h >= inner_top && y <= inner_bottom {
                        let row_r = Rect::new(inner_x, y, inner_w, item_row_h);
                        let disabled = item.disabled || item.state == 1;
                        let hov = interactive
                            && pointer.y >= inner_top
                            && pointer.y <= inner_bottom
                            && row_r.contains(pointer.x, pointer.y);
                        if hov && (pointer.left_pressed || pointer.dx != 0. || pointer.dy != 0.) {
                            self.selected_item_ptr = item.ptr;
                            inspected_item = Some(item);
                        } else if inspected_item.is_none() && item.ptr == self.selected_item_ptr {
                            inspected_item = Some(item);
                        }

                        let bg = if item.ptr == self.selected_item_ptr {
                            theme.accent_soft.with_alpha(0.55)
                        } else {
                            theme.surface_alt.with_alpha(0.68)
                        };
                        surface.rect(row_r.x, row_r.y, row_r.w, row_r.h, bg.to_array(), 7.0);
                        surface.outline(
                            row_r.x,
                            row_r.y,
                            row_r.w,
                            row_r.h,
                            if hov {
                                theme.accent.with_alpha(0.85).to_array()
                            } else {
                                theme.surface_border.with_alpha(0.65).to_array()
                            },
                            7.0,
                            1.0,
                        );

                        let title_col = if disabled {
                            theme.text_muted.to_array()
                        } else {
                            theme.text_primary.to_array()
                        };
                        surface.text(
                            row_r.x + 12.0,
                            row_r.y + 14.0,
                            &item.title,
                            0.78,
                            title_col,
                            0,
                        );

                        let ctrl_w = (inner_w * 0.42).clamp(132.0, 220.0);
                        let ctrl_r = Rect::new(
                            row_r.x + row_r.w - ctrl_w - 10.0,
                            row_r.y + 7.0,
                            ctrl_w,
                            row_r.h - 14.0,
                        );

                        match &item.kind {
                            SettingValueKind::Bool(val) => {
                                let val = *val;
                                let label = if !item.display_value.is_empty() {
                                    item.display_value.as_str()
                                } else if val {
                                    "ON"
                                } else {
                                    "OFF"
                                };
                                draw_button(
                                    surface,
                                    ctrl_r,
                                    label,
                                    val,
                                    hov && !disabled,
                                    !disabled,
                                    theme,
                                );
                                if interactive && !disabled && pointer.left_pressed && hov {
                                    out.mutation = Some(SettingsMutation::SetBool {
                                        ptr: item.ptr,
                                        value: !val,
                                    });
                                }
                            }
                            SettingValueKind::Float {
                                val,
                                min,
                                max,
                                step: _,
                            } => {
                                let (val, min, max) = (*val, *min, *max);
                                let span = (max - min).abs().max(0.0001);
                                let norm = ((val - min) / span).clamp(0.0, 1.0);
                                let sl_r = Rect::new(ctrl_r.x, ctrl_r.y - 2.0, ctrl_r.w, 30.0);
                                let readout = if !item.display_value.is_empty() {
                                    item.display_value.clone()
                                } else {
                                    format!("{val:.2}")
                                };
                                draw_slider(
                                    surface,
                                    sl_r,
                                    "",
                                    &readout,
                                    norm,
                                    hov && !disabled,
                                    theme.accent,
                                    theme,
                                );
                                if interactive && !disabled {
                                    if pointer.left_pressed
                                        && ctrl_r.contains(pointer.x, pointer.y)
                                    {
                                        self.dragging_ptr = Some(item.ptr);
                                    }
                                    if self.dragging_ptr == Some(item.ptr) && pointer.left_down {
                                        let n = ((pointer.x - ctrl_r.x) / ctrl_r.w.max(1.0))
                                            .clamp(0.0, 1.0);
                                        let new_val = min + n * span;
                                        let send = self
                                            .last_sent_float
                                            .is_none_or(|(p, prev)| {
                                                p != item.ptr || (new_val - prev).abs() >= span * 0.015
                                            });
                                        if send {
                                            self.last_sent_float = Some((item.ptr, new_val));
                                            out.mutation = Some(SettingsMutation::SetFloat {
                                                ptr: item.ptr,
                                                value: new_val,
                                            });
                                        }
                                    }
                                }
                            }
                            SettingValueKind::IntSlider {
                                val,
                                min,
                                max,
                                step: _,
                            } => {
                                let (val, min, max) = (*val, *min, *max);
                                let span = (i64::from(max) - i64::from(min)).max(1) as f32;
                                let norm = ((i64::from(val) - i64::from(min)) as f32 / span).clamp(0.0, 1.0);
                                let sl_r = Rect::new(ctrl_r.x, ctrl_r.y - 2.0, ctrl_r.w, 30.0);
                                draw_slider(
                                    surface,
                                    sl_r,
                                    "",
                                    &format!("{val}"),
                                    norm,
                                    hov && !disabled,
                                    theme.accent,
                                    theme,
                                );
                                if interactive && !disabled {
                                    if pointer.left_pressed
                                        && ctrl_r.contains(pointer.x, pointer.y)
                                    {
                                        self.dragging_ptr = Some(item.ptr);
                                    }
                                    if self.dragging_ptr == Some(item.ptr) && pointer.left_down {
                                        let n = ((pointer.x - ctrl_r.x) / ctrl_r.w.max(1.0))
                                            .clamp(0.0, 1.0);
                                        let new_val = (min as f32 + n * span).round() as i32;
                                        if new_val != val {
                                            out.mutation = Some(SettingsMutation::SetInt {
                                                ptr: item.ptr,
                                                value: new_val.clamp(min, max),
                                            });
                                        }
                                    }
                                }
                            }
                            SettingValueKind::Int {
                                val,
                                min,
                                max,
                                step,
                            } => {
                                let (val, min, max, step) = (*val, *min, *max, *step);
                                let s = step.max(1);
                                let btn_w = 30.0_f32;
                                let minus_r = Rect::new(ctrl_r.x, ctrl_r.y, btn_w, ctrl_r.h);
                                let plus_r = Rect::new(
                                    ctrl_r.x + ctrl_r.w - btn_w,
                                    ctrl_r.y,
                                    btn_w,
                                    ctrl_r.h,
                                );
                                let m_hov = interactive && minus_r.contains(pointer.x, pointer.y);
                                let p_hov = interactive && plus_r.contains(pointer.x, pointer.y);
                                draw_button(surface, minus_r, "-", false, m_hov, !disabled, theme);
                                draw_button(surface, plus_r, "+", false, p_hov, !disabled, theme);
                                let readout = if !item.display_value.is_empty() {
                                    item.display_value.clone()
                                } else if max > min && max <= 64 {
                                    format!("{} / {}", i64::from(val) - i64::from(min) + 1, i64::from(max) - i64::from(min) + 1)
                                } else {
                                    format!("{val}")
                                };
                                surface.text(
                                    ctrl_r.x + ctrl_r.w * 0.5,
                                    ctrl_r.y + 7.0,
                                    &readout,
                                    0.80,
                                    theme.text_primary.to_array(),
                                    1,
                                );
                                if interactive && !disabled && pointer.left_pressed {
                                    let make_mut = |next: i32| {
                                        if item.is_u8 {
                                            SettingsMutation::SetU8 {
                                                ptr: item.ptr,
                                                value: next.clamp(0, u8::MAX as i32) as u8,
                                            }
                                        } else if item.is_64bit {
                                            SettingsMutation::SetInt64 {
                                                ptr: item.ptr,
                                                value: i64::from(next),
                                            }
                                        } else {
                                            SettingsMutation::SetInt {
                                                ptr: item.ptr,
                                                value: next,
                                            }
                                        }
                                    };
                                    if m_hov {
                                        out.mutation = Some(make_mut(val.saturating_sub(s).max(min)));
                                    } else if p_hov {
                                        out.mutation = Some(make_mut(val.saturating_add(s).min(max.max(min))));
                                    }
                                }
                            }
                            SettingValueKind::HashEnum { label, idx, max } => {
                                let (idx, max) = (*idx, *max);
                                let btn_w = 28.0_f32;
                                let minus_r = Rect::new(ctrl_r.x, ctrl_r.y, btn_w, ctrl_r.h);
                                let plus_r = Rect::new(
                                    ctrl_r.x + ctrl_r.w - btn_w,
                                    ctrl_r.y,
                                    btn_w,
                                    ctrl_r.h,
                                );
                                let m_hov = interactive && minus_r.contains(pointer.x, pointer.y);
                                let p_hov = interactive && plus_r.contains(pointer.x, pointer.y);
                                let can_step = !disabled && max > 0;
                                draw_button(surface, minus_r, "<", false, m_hov, can_step, theme);
                                draw_button(surface, plus_r, ">", false, p_hov, can_step, theme);
                                surface.text(
                                    ctrl_r.x + ctrl_r.w * 0.5,
                                    ctrl_r.y + 7.0,
                                    label,
                                    0.76,
                                    theme.text_primary.to_array(),
                                    1,
                                );
                                if interactive && can_step && pointer.left_pressed {
                                    if m_hov {
                                        let next = if idx <= 0 { max } else { idx - 1 };
                                        out.mutation = Some(SettingsMutation::SetHashEnumIndex {
                                            ptr: item.ptr,
                                            idx: next,
                                        });
                                    } else if p_hov {
                                        let next = if idx >= max { 0 } else { idx + 1 };
                                        out.mutation = Some(SettingsMutation::SetHashEnumIndex {
                                            ptr: item.ptr,
                                            idx: next,
                                        });
                                    }
                                }
                            }
                            SettingValueKind::Action => {
                                draw_button(
                                    surface,
                                    ctrl_r,
                                    "Run",
                                    false,
                                    hov && !disabled,
                                    !disabled,
                                    theme,
                                );
                                if interactive
                                    && !disabled
                                    && pointer.left_pressed
                                    && ctrl_r.contains(pointer.x, pointer.y)
                                {
                                    out.mutation = if self.snapshot.is_pengvin {
                                        crate::custom_pengvin::action_mutation_for_item(item)
                                    } else {
                                        Some(SettingsMutation::TriggerAction { ptr: item.ptr })
                                    };
                                }
                            }
                            SettingValueKind::Preview => {
                                surface.text(
                                    ctrl_r.x + ctrl_r.w * 0.5,
                                    ctrl_r.y + 7.0,
                                    "Preview",
                                    0.74,
                                    theme.text_muted.to_array(),
                                    1,
                                );
                            }
                            SettingValueKind::Unknown(_) => {
                                surface.text(
                                    ctrl_r.x + ctrl_r.w * 0.5,
                                    ctrl_r.y + 7.0,
                                    "...",
                                    0.72,
                                    theme.text_muted.to_array(),
                                    1,
                                );
                            }
                        }
                    }
                    y += item_row_h + item_gap;
                }
                y += 6.0;
            }

            // Compact scrollbar indicator.
            if max_scroll > 1.0 {
                let track_x = list_r.x + list_r.w - 7.0;
                let thumb_h = ((inner_h / total_h) * inner_h).clamp(24.0, inner_h);
                let thumb_y = inner_top + (self.scroll_px / max_scroll) * (inner_h - thumb_h);
                surface.rect(
                    track_x,
                    inner_top,
                    4.0,
                    inner_h,
                    theme.surface_alt.with_alpha(0.6).to_array(),
                    2.0,
                );
                surface.rect(
                    track_x,
                    thumb_y,
                    4.0,
                    thumb_h,
                    theme.accent.with_alpha(0.85).to_array(),
                    2.0,
                );
            }
        }

        // 3. RIGHT DESCRIPTION INSPECTOR.
        draw_panel_shell(surface, fonts, insp_r, "DETAILS", "", theme);
        let ix = insp_r.x + 14.0;
        let iy = insp_r.y + 52.0;
        if let Some(item) = inspected_item {
            fonts.draw_heading(surface, ix, iy, &item.title, 15.0, theme.text_primary);
            let desc_text = if item.desc.is_empty() {
                "Hover or select a setting row to inspect its details."
            } else {
                item.desc.as_str()
            };
            let max_chars = ((insp_r.w - 28.0) / 7.2).floor().max(18.0) as usize;
            let mut ly = iy + 28.0;
            for line in wrap_text(desc_text, max_chars).into_iter().take(12) {
                surface.text(ix, ly, &line, 0.74, theme.text_muted.to_array(), 0);
                ly += 18.0;
            }
        } else {
            let max_chars = ((insp_r.w - 28.0) / 7.2).floor().max(18.0) as usize;
            let mut ly = iy;
            for line in wrap_text(
                "Hover any option on the left\nto view its description here.",
                max_chars,
            ) {
                surface.text(ix, ly, &line, 0.76, theme.text_muted.to_array(), 0);
                ly += 18.0;
            }
        }

        out
    }
}

pub(crate) fn wrap_text(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            if !cur.is_empty() && cur.len() + 1 + word.len() > max_chars {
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
pub fn enumerate_int_options(
    min: i32,
    max: i32,
    step: i32,
    val: i32,
    cap: usize,
) -> (Vec<i32>, usize) {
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
    let selected_idx = values
        .iter()
        .position(|&v| v == val)
        .unwrap_or_else(|| {
            let max_i = values.len().saturating_sub(1);
            ((val.saturating_sub(min)) / s).clamp(0, max_i as i32) as usize
        });
    (values, selected_idx)
}

/// Unpacks a `SettingItem<u8>` word at `+0x68` (`0x1423a138e`: `[val, min, max, step]` bytes).
pub fn unpack_u8_setting_word(raw_word: u32) -> (i32, i32, i32, i32) {
    let b = raw_word.to_le_bytes();
    (
        i32::from(b[0]),
        i32::from(b[1]),
        i32::from(b[2]).max(i32::from(b[1])),
        i32::from(b[3]).max(1),
    )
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
    range: (i32, i32, i32),
    values: HashMap<i32, String>,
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
            item.live_value = live.get(&item.title)
                .filter(|s| unique && !s.trim().is_empty()).cloned().unwrap_or_default();
            let range = match item.kind {
                SettingValueKind::Int { min, max, step, .. } => (min, max, step),
                SettingValueKind::HashEnum { max, .. } => (0, max, 1),
                SettingValueKind::Unknown(_) => {
                    item.display_value.clone_from(&item.live_value);
                    continue;
                }
                _ => continue,
            };
            let mut row = previous.remove(&item.ptr).filter(|r| {
                unique && r.title == item.title && r.template == item.template_hash
                    && r.format == item.format_hash && r.range == range
            }).unwrap_or_else(|| RowLabels {
                title: item.title.clone(), template: item.template_hash, format: item.format_hash,
                range, ..Default::default()
            });
            let labels = &mut row.values;
            match &item.kind {
                SettingValueKind::Int { val, min, max, step } => {
                    if !item.live_value.is_empty() {
                        labels.insert(*val, item.live_value.clone());
                    }
                    let resolve = |v| {
                        (item.format_hash != 0).then(|| convert(item.format_hash, v)).flatten()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| labels.get(&v).cloned())
                    };
                    item.display_value = resolve(*val).unwrap_or_else(|| val.to_string());
                    let (values, selected) = enumerate_int_options(*min, *max, *step, *val, MAX_CHOICES);
                    // A long numeric range has no complete choice list. Never publish a
                    // truncated list or point a selection at a different integer.
                    let complete = values.last().is_some_and(|last|
                        last.checked_add((*step).max(1)).is_none_or(|next| next > *max))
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
                    labels.insert(*idx, item.display_value.clone());
                    let complete = (0..=*max).contains(idx) && *max < MAX_CHOICES as i32;
                    item.option_count = if complete { *max as usize + 1 } else { 0 };
                    item.selected_option = if complete { *idx as usize } else { 0 };
                    item.options = if item.option_count > 1 {
                        (0..item.option_count as i32).map(|i| labels.get(&i).cloned())
                            .collect::<Option<Vec<_>>>().unwrap_or_default()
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

fn copy_settings_vm(mem: Memory, vm: usize) -> Option<RawSettings> {
    let tab_count = settings_tab_count(mem, vm)?;
    let tabs_arr = unsafe { mem.read_val::<usize>(vm + VM_TABS_PTR_ARR_OFF) }
        .filter(|&p| is_canonical_ptr(p))?;
    let active_tab = unsafe { mem.read_val::<u32>(vm + VM_ACTIVE_TAB_IDX_OFF) }? as usize;
    if active_tab >= tab_count {
        return None;
    }
    // Snapshot every tab under the same manager lock. A partial set would shift live indices.
    let tabs = (0..tab_count).map(|idx| {
        let ptr = unsafe { mem.read_val::<usize>(tabs_arr + idx * 8) }.filter(|&p| is_canonical_ptr(p))?;
        let mut bytes = [0; 17];
        mem.read(ptr + VM_TAB_ID_OFF, &mut bytes).then(|| SettingsTabInfo::decode(idx, &bytes))
    }).collect::<Option<Vec<_>>>()?;
    let is_pengvin = tabs.iter().any(|tab| tab.id & PENGVIN_TAB_MASK == PENGVIN_TAB_TAG);

    let items_obj = vm + VM_ITEMS_OFF;
    let sec_count = unsafe { mem.read_val::<u32>(items_obj + ITEMS_SEC_COUNT_OFF) }
        .unwrap_or(0)
        .min(32) as usize;
    let sec_arr = unsafe { mem.read_val::<usize>(items_obj + ITEMS_SEC_ARR_OFF) }.unwrap_or(0);
    let mut sections = Vec::with_capacity(sec_count);

    if is_canonical_ptr(sec_arr) {
        for s_idx in 0..sec_count {
            let sec_addr = sec_arr + s_idx * SECTION_VEC_STRIDE;
            let count = unsafe { mem.read_val::<u32>(sec_addr + SEC_ITEM_COUNT_OFF) }
                .unwrap_or(0)
                .min(128) as usize;
            let items_ptr =
                unsafe { mem.read_val::<usize>(sec_addr + SEC_ITEMS_PTR_OFF) }.unwrap_or(0);
            let sec_hash = unsafe { mem.read_val::<u32>(sec_addr + SEC_TITLE_HASH_OFF) }.unwrap_or(0);
            let mut items = Vec::with_capacity(count);
            if is_canonical_ptr(items_ptr) {
                for i_idx in 0..count {
                    let Some(item_ptr) = (unsafe { mem.read_val::<usize>(items_ptr + i_idx * 8) })
                        .filter(|&p| is_canonical_ptr(p))
                    else {
                        continue;
                    };
                    let state = unsafe { mem.read_val::<u8>(item_ptr + ITEM_STATE_OFF) }.unwrap_or(0);
                    if state == 2 {
                        continue; // Hidden row
                    }
                    let tpl = unsafe { mem.read_val::<u32>(item_ptr + ITEM_TEMPLATE_HASH_OFF) }
                        .unwrap_or(0);
                    let format_hash =
                        unsafe { mem.read_val::<u32>(item_ptr + ITEM_FORMAT_HASH_OFF) }
                            .unwrap_or(0);
                    let alt_format_hash =
                        unsafe { mem.read_val::<u32>(item_ptr + ITEM_ALT_FORMAT_HASH_OFF) }
                            .unwrap_or(0);
                    let disabled_hash =
                        unsafe { mem.read_val::<u32>(item_ptr + ITEM_DISABLED_HASH_OFF) }
                            .unwrap_or(0);
                    let action_hash =
                        unsafe { mem.read_val::<u32>(item_ptr + ITEM_ACTION_HASH_OFF) }.unwrap_or(0);
                    // PengActionItem ends at +0x60. Empty action placeholders have no callback.
                    let header_only = is_pengvin && tpl == TPL_ACTION;
                    let disabled = state == 1 || (header_only && action_hash == 0);
                    let base_addr = crate::fwui_hooks::title_base_addr();
                    let vt60_fn1 = (!header_only)
                        .then(|| unsafe { mem.read_val::<usize>(item_ptr + ITEM_VT60_OFF) })
                        .flatten()
                        .filter(|&vt| is_canonical_ptr(vt))
                        .and_then(|vt| unsafe { mem.read_val::<usize>(vt + 0x08) });
                    let is_u8 =
                        base_addr != 0 && vt60_fn1 == Some(base_addr + FN_ON_CHANGED_U8_RVA);
                    let is_64bit = base_addr != 0
                        && matches!(
                            vt60_fn1,
                            Some(f)
                                if f == base_addr + FN_ON_CHANGED_U64_RVA
                                    || f == base_addr + FN_ON_CHANGED_I64_RVA
                        );
                    let mut raw_fields = [format_hash, 0, 0, 0, 0];
                    if !header_only {
                        let offsets = [ITEM_VALUE_OFF, ITEM_MIN_OFF, ITEM_MAX_OFF, ITEM_STEP_OFF];
                        for (field, offset) in raw_fields[1..].iter_mut().zip(offsets) {
                            *field = unsafe { mem.read_val::<u32>(item_ptr + offset) }.unwrap_or(0);
                        }
                    }
                    let title_hash =
                        unsafe { mem.read_val::<u32>(item_ptr + ITEM_TITLE_HASH_OFF) }.unwrap_or(0);
                    let desc_hash =
                        unsafe { mem.read_val::<u32>(item_ptr + ITEM_DESC_HASH_OFF) }.unwrap_or(0);
                    let kind = match tpl {
                        TPL_BOOL | TPL_BOOL_ALT => {
                            let v = unsafe { mem.read_val::<u8>(item_ptr + ITEM_VALUE_OFF) }
                                .unwrap_or(0)
                                == 1;
                            SettingValueKind::Bool(v)
                        }
                        TPL_FLOAT => {
                            if is_small_int_slider_raw(raw_fields[3]) {
                                let val = raw_fields[1] as i32;
                                let min = raw_fields[2] as i32;
                                let max = (raw_fields[3] as i32).max(min.saturating_add(1));
                                let step = (raw_fields[4] as i32).max(1);
                                SettingValueKind::IntSlider { val, min, max, step }
                            } else {
                                let val = f32::from_bits(raw_fields[1]);
                                let min = f32::from_bits(raw_fields[2]);
                                let max = f32::from_bits(raw_fields[3]);
                                let step = f32::from_bits(raw_fields[4]);
                                let val = if val.is_finite() { val } else { 0.0 };
                                let min = if min.is_finite() { min } else { 0.0 };
                                let max = if max.is_finite() { max } else { 1.0 };
                                let step = if step.is_finite() && step > 0.0 {
                                    step
                                } else {
                                    0.05
                                };
                                SettingValueKind::Float {
                                    val,
                                    min,
                                    max: max.max(min + 0.001),
                                    step,
                                }
                            }
                        }
                        TPL_INT_A | TPL_INT_B | TPL_CTRL_SCHEME | TPL_ALT_3 | TPL_ALT_5
                        | TPL_ALT_9 | TPL_DEFAULT => {
                            if tpl == TPL_INT_B && format_hash == 0 && alt_format_hash != 0 {
                                // Case-8 calibration/sub-screen items (`0x1423a4ff7`): e.g.
                                // Safe Zone (`is_u8`, packed `0x01010000`) and Brightness Calibration
                                // (`0..30`).
                                if is_u8 {
                                    SettingValueKind::Action
                                } else if raw_fields[3] > raw_fields[2] && raw_fields[3] <= 100 {
                                    SettingValueKind::IntSlider {
                                        val: raw_fields[1] as i32,
                                        min: raw_fields[2] as i32,
                                        max: raw_fields[3] as i32,
                                        step: (raw_fields[4] as i32).max(1),
                                    }
                                } else {
                                    SettingValueKind::Action
                                }
                            } else {
                                let (val, min, max, step) = if is_u8 {
                                    // ABI verified 0x1423a138e: u8 val/min/max/step packed at +0x68..+0x6B.
                                    unpack_u8_setting_word(raw_fields[1])
                                } else if is_64bit {
                                    let v64 =
                                        unsafe { mem.read_val::<i64>(item_ptr + ITEM_VALUE_OFF) }
                                            .unwrap_or(0);
                                    let mn64 =
                                        unsafe { mem.read_val::<i64>(item_ptr + ITEM_MIN64_OFF) }
                                            .unwrap_or(0);
                                    let mx64 =
                                        unsafe { mem.read_val::<i64>(item_ptr + ITEM_MAX64_OFF) }
                                            .unwrap_or(mn64);
                                    let narrow = |n: i64| n.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                                    (narrow(v64), narrow(mn64), narrow(mx64.max(mn64)), 1)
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
                                        val,
                                        min,
                                        max,
                                        step,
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
                    items.push(RawSetting {
                        item_ptr, tpl, action_hash, format_hash, alt_format_hash, disabled_hash,
                        title_hash, desc_hash, state, disabled, is_64bit, is_u8, raw_fields, kind,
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
        let title = if sec_hash != 0 {
            resolve_localized_text(mem, sec_hash).unwrap_or_default()
        } else {
            String::new()
        };
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let RawSetting { item_ptr, tpl, action_hash, format_hash, alt_format_hash, disabled_hash,
                title_hash, desc_hash, state, disabled, is_64bit, is_u8, raw_fields, mut kind } = row;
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
            let item_desc = if desc_hash != 0 {
                resolve_localized_text(mem, desc_hash).unwrap_or_default()
            } else {
                String::new()
            };
            let converter_vt_rva = if format_hash != 0 {
                lookup_ui_converter(mem, format_hash)
                    .map(|(_, vt)| vt)
                    .unwrap_or(0)
            } else {
                0
            };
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
                            ConverterInput::Float {
                                val: *val,
                                min: *min,
                                max: *max,
                            },
                        )
                        .unwrap_or_else(|| format!("{val:.2}"))
                    } else {
                        format!("{val:.2}")
                    };
                    (label, Vec::new(), 0, 0)
                }
                SettingValueKind::IntSlider { val, .. } => {
                    (format!("{val}"), Vec::new(), 0, 0)
                }
                SettingValueKind::Int { .. } | SettingValueKind::HashEnum { .. }
                | SettingValueKind::Unknown(_) => (String::new(), Vec::new(), 0, 0),
                SettingValueKind::Action => ("Edit".to_owned(), Vec::new(), 0, 0),
                SettingValueKind::Preview => ("Preview".to_owned(), Vec::new(), 0, 0),
            };
            items.push(SettingItemInfo {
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
pub fn apply_settings_mutation(mem: Memory, mutation: SettingsMutation) -> bool {
    let call_on_changed = |item_ptr: usize| -> bool {
        let Some(vt60) =
            (unsafe { mem.read_val::<usize>(item_ptr + ITEM_VT60_OFF) }).filter(|&p| is_canonical_ptr(p))
        else {
            return false;
        };
        let Some(on_changed) =
            (unsafe { mem.read_val::<usize>(vt60 + 0x08) }).filter(|&p| is_canonical_ptr(p))
        else {
            return false;
        };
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
            if !is_canonical_ptr(ptr) || !value.is_finite() {
                return false;
            }
            let min = unsafe { mem.read_val::<f32>(ptr + ITEM_MIN_OFF) }
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
            let max = unsafe { mem.read_val::<f32>(ptr + ITEM_MAX_OFF) }
                .filter(|v| v.is_finite())
                .unwrap_or(1.0);
            let clamped = value.clamp(min, max.max(min));
            (unsafe { mem.write(ptr + ITEM_VALUE_OFF, &clamped.to_le_bytes()) }) && call_on_changed(ptr)
        }
        SettingsMutation::SetU8 { ptr, value } => {
            if !is_canonical_ptr(ptr) {
                return false;
            }
            // ABI verified 0x1423a138e: u8 min at +0x69, u8 max at +0x6A, u8 val at +0x68.
            let min = unsafe { mem.read_val::<u8>(ptr + ITEM_VALUE_OFF + 1) }.unwrap_or(0);
            let max = unsafe { mem.read_val::<u8>(ptr + ITEM_VALUE_OFF + 2) }.unwrap_or(u8::MAX);
            let clamped = value.clamp(min, max.max(min));
            (unsafe { mem.write(ptr + ITEM_VALUE_OFF, &[clamped]) }) && call_on_changed(ptr)
        }
        SettingsMutation::SetInt { ptr, value } => {
            if !is_canonical_ptr(ptr) {
                return false;
            }
            let min = unsafe { mem.read_val::<i32>(ptr + ITEM_MIN_OFF) }.unwrap_or(i32::MIN);
            let max = unsafe { mem.read_val::<i32>(ptr + ITEM_MAX_OFF) }.unwrap_or(i32::MAX);
            let clamped = value.clamp(min, max.max(min));
            (unsafe { mem.write(ptr + ITEM_VALUE_OFF, &clamped.to_le_bytes()) }) && call_on_changed(ptr)
        }
        SettingsMutation::SetInt64 { ptr, value } => {
            if !is_canonical_ptr(ptr) {
                return false;
            }
            let min = unsafe { mem.read_val::<i64>(ptr + ITEM_MIN64_OFF) }.unwrap_or(i64::MIN);
            let max = unsafe { mem.read_val::<i64>(ptr + ITEM_MAX64_OFF) }.unwrap_or(i64::MAX);
            let clamped = value.clamp(min, max.max(min));
            (unsafe { mem.write(ptr + ITEM_VALUE_OFF, &clamped.to_le_bytes()) }) && call_on_changed(ptr)
        }
        SettingsMutation::SetHashEnumIndex { ptr, idx } => {
            if !is_canonical_ptr(ptr) {
                return false;
            }
            let max = unsafe { mem.read_val::<i32>(ptr + ITEM_STEP_OFF) }.unwrap_or(0).max(0);
            let clamped = idx.clamp(0, max);
            (unsafe { mem.write(ptr + ITEM_MIN_OFF, &clamped.to_le_bytes()) }) && call_on_changed(ptr)
        }
        SettingsMutation::TriggerPengvinAction { action_hash } => {
            let base = crate::fwui_hooks::title_base_addr();
            if action_hash == 0 || base == 0 {
                return false;
            }
            let args = [&action_hash as *const u32 as u64, 0, 0x48];
            // ABI verified 0x14230bb90 & pengvin_menu/menu.rs:1740,1767: PengVIn action dispatch via TriggerFlowAction(&action_hash, 0, 0x48).
            unsafe { mem.call_win64(base + FN_TRIGGER_FLOW_ACTION_RVA, &args) }
                .is_ok_and(|result| result as u32 != 0)
        }
        SettingsMutation::TriggerAction { ptr } => {
            if !is_canonical_ptr(ptr) {
                return false;
            }
            call_on_changed(ptr)
        }
        SettingsMutation::RestoreTab { vm_ptr } => {
            let base = crate::fwui_hooks::title_base_addr();
            if base == 0 || vm_ptr < 0x10000 {
                return false;
            }
            // ABI verified 0x1423a70b0: (vm: usize) -> void.
            unsafe { mem.call_win64(base + FN_SETTINGS_RESTORE_TAB_RVA, &[vm_ptr as u64]) }.is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_text_splits_cleanly_at_word_boundaries() {
        let lines = wrap_text("Adjust master audio volume for ambient sound effects.", 24);
        assert!(lines.len() >= 2);
        assert!(lines.iter().all(|l| l.len() <= 24));
        let multi = wrap_text("First line\nSecond line", 40);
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

    fn int_snapshot(val: i32, min: i32, max: i32, step: i32) -> SettingsSnapshot {
        let mut item = crate::custom_pengvin::test_action(0);
        item.kind = SettingValueKind::Int { val, min, max, step };
        item.format_hash = 1;
        SettingsSnapshot {
            sections: vec![SettingsSectionInfo { title: String::new(), items: vec![item] }],
            ..Default::default()
        }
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
        use pengvin_mod::input::{VK_E, VK_Q};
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
            let mut press = |keys| keyboard_row(&snap, keys, &mut selected, &mut scroll, 50., pengvin);
            assert_eq!(press(MenuKeys { right: true, ..Default::default() }), Some(SettingsMutation::SetInt { ptr: 1, value: 5 }));
            press(MenuKeys { down: true, ..Default::default() });
            assert_eq!(press(MenuKeys { enter: true, ..Default::default() }), Some(SettingsMutation::SetBool { ptr: 3, value: true }));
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
            keyboard_row(&snap, keys, &mut selected, &mut scroll, 100., true)
        };
        let left = MenuKeys { left: true, ..Default::default() };
        assert_eq!(press(SettingValueKind::Float { val: 0.5, min: 0., max: 1., step: 0.25 }, left),
            Some(SettingsMutation::SetFloat { ptr: 17, value: 0.25 }));
        assert_eq!(press(SettingValueKind::HashEnum { label: String::new(), idx: 0, max: 7 }, left),
            Some(SettingsMutation::SetHashEnumIndex { ptr: 17, idx: 7 }));
        assert_eq!(press(SettingValueKind::Action, MenuKeys { enter: true, ..Default::default() }),
            Some(SettingsMutation::TriggerPengvinAction { action_hash: 42 }));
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
                Some(if v == val { "  ".into() } else { v.to_string() })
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
            let mut snap = int_snapshot(0, 0, max, 1);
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
        assert_eq!(
            enumerate_int_options(0, 10, 1, 0, 32),
            ((0..=10).collect::<Vec<_>>(), 0)
        );
        assert_eq!(enumerate_int_options(1, 4, 1, 3, 32), (vec![1, 2, 3, 4], 2));
        assert_eq!(enumerate_int_options(0, 6, 2, 4, 32), (vec![0, 2, 4, 6], 2));
        assert_eq!(enumerate_int_options(0, 100, 1, 50, 32).0.len(), 32);
        assert_eq!(enumerate_int_options(0, 100, 1, 50, 32).1, 31);
    }
}
