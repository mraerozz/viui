//! Custom Weapon & Gear Selector replacing the stock `Tab` wheel:
//! - **2-Tab 8-Slot Radial Wheel (`WEAPONS | ITEMS`)** built on verified engine category/slot
//!   bindings (`WheelCategory`), with per-slot in-place scrolling (including trunk/stashed
//!   longarms), live Body Armor / Gear ON-OFF status, consumable counts, and trunk actions.
//! - **PC Horizontal Hotbar** (bottom-center bar with `0–9`, scroll, and click equip).
//! Decoupled `SlotGroup` builders make it straightforward for future Luau packs to define 4, 6, 8,
//! or more custom slots over the exact same `WeaponSnapshot` data.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::{Duration, Instant};

use pengvin_mod::overlay::{MeshVertex, Overlay};

use crate::fwui_hooks::{
    NativeArtwork, NativeArtworkAnchor, QuickSelectSlot, QuickSelectSnapshot, PromptsBarSnapshot,
    QuickSelectTab, QuickSelectTarget, is_canonical_ptr,
};
use crate::ui_kit::{
    BONE, EditorialGrid, Scrim, body, body_scale, figure_scale, display, draw_directional_scrim, draw_footer_legend,
    draw_hairline, draw_keycap, draw_wayfinding_bar, wash,
};
use crate::input::PointerFrame;
use crate::layout::HudLayout;
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell_ex};
use crate::state::{
    InventoryItemEntry, WEAPON_UNARMED, WeaponCommand, WeaponEntry, WeaponSnapshot, WheelCategory,
};
use crate::theme::{ColorRgba, ResolvedTheme};

/// Delay before showing the radial wheel & slow-mo while `Tab` is held so short taps stay instant.
pub const TAB_VISUAL_DELAY: Duration = Duration::from_millis(90);
/// Release threshold under which `Tab` acts as a quick-draw / quick-holster toggle.
pub const TAB_SHORT_PRESS_MAX: Duration = Duration::from_millis(180);

const WHEEL_SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickSelectAction {
    ToggleTab,
    ActivateItem(QuickSelectTarget),
    UseHealth,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeaponStyle {
    #[default]
    RadialWheel,
    Hotbar,
}

impl WeaponStyle {
    pub const fn label(self) -> &'static str {
        match self {
            Self::RadialWheel => "Wheel",
            Self::Hotbar => "Hotbar",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WheelTab {
    #[default]
    Weapons,
    Items,
}

/// Decoupled slot definition for a radial wheel sector (mirrors what Luau packs will bind).
pub struct SlotGroup<'a> {
    pub title: &'static str,
    pub items: Vec<WheelSlotEntry<'a>>,
}

/// Unified entry shown in a radial wheel wedge (carried/stashed weapon, tool, gear, or empty slot).
#[derive(Clone, Copy)]
pub enum WheelSlotEntry<'a> {
    Weapon(&'a WeaponEntry),
    Inventory(&'a InventoryItemEntry),
    Empty,
}

impl<'a> WheelSlotEntry<'a> {
    pub fn name(&self) -> &str {
        match self {
            Self::Weapon(w) => w.name.as_str(),
            Self::Inventory(it) => it.name.as_str(),
            Self::Empty => "+",
        }
    }

    pub fn sublabel(&self, ped_armor: f32) -> String {
        match self {
            Self::Empty => "Scroll for Trunk".to_owned(),
            Self::Weapon(w) => {
                if w.is_unarmed {
                    "Holster".to_owned()
                } else if w.in_trunk {
                    if w.ammo >= 0 {
                        format!("STASH | {}", w.ammo)
                    } else {
                        "STASH".to_owned()
                    }
                } else if w.ammo >= 0 && w.clip_size > 0 {
                    format!("{} | {}", w.clip_size, w.ammo)
                } else if w.ammo >= 0 {
                    format!("Ammo {}", w.ammo)
                } else {
                    "Ready".to_owned()
                }
            }
            Self::Inventory(it) => match it.category {
                WheelCategory::BodyArmor => {
                    if ped_armor > 1.0 || it.is_equipped {
                        if ped_armor > 1.0 {
                            format!("ON ({:.0}%)", ped_armor.clamp(0.0, 100.0))
                        } else {
                            "ON".to_owned()
                        }
                    } else {
                        "OFF".to_owned()
                    }
                }
                WheelCategory::Consumable | WheelCategory::Medicine => {
                    format!("x{}", it.quantity.max(1))
                }
                _ => {
                    if it.is_equipped {
                        "ON".to_owned()
                    } else if it.quantity > 1 {
                        format!("x{}", it.quantity)
                    } else {
                        "OFF".to_owned()
                    }
                }
            },
        }
    }

    pub fn is_active(&self, current_weapon_hash: u32, ped_armor: f32) -> bool {
        match self {
            Self::Empty => false,
            Self::Weapon(w) => !w.in_trunk && w.hash == current_weapon_hash,
            Self::Inventory(it) => match it.category {
                WheelCategory::BodyArmor => it.is_equipped || ped_armor > 1.0,
                _ => it.is_equipped,
            },
        }
    }

    pub fn action_label(&self) -> &'static str {
        match self {
            Self::Empty => "Empty",
            Self::Weapon(w) => {
                if w.in_trunk {
                    "Take from Trunk"
                } else {
                    "Equip"
                }
            }
            Self::Inventory(it) => {
                if it.is_stackable
                    || matches!(it.category, WheelCategory::Consumable | WheelCategory::Medicine)
                {
                    "Use"
                } else if it.is_equipped {
                    "Take Off"
                } else {
                    "Put On"
                }
            }
        }
    }

    pub fn command(&self) -> Option<WeaponCommand> {
        match self {
            Self::Empty => None,
            Self::Weapon(w) => Some(
                if w.in_trunk
                    && let Some(guid) = w.guid
                {
                    WeaponCommand::EquipFromStash {
                        guid,
                        item_hash: w.hash,
                        slot_id: w.slot_id,
                        from_veh_trunk: w.from_veh_trunk,
                    }
                } else {
                    WeaponCommand::Equip(w.hash)
                },
            ),
            Self::Inventory(it) => Some(WeaponCommand::ToggleInventoryItem {
                guid: it.guid,
                item_hash: it.item_hash,
                category: it.category,
                is_equipped: it.is_equipped,
                is_stackable: it.is_stackable,
            }),
        }
    }
}

pub fn is_trunk_context(weapons: &WeaponSnapshot) -> bool {
    weapons.trunk_prompt_active || weapons.near_trunk
}

// Stock clockwise category bindings. Paired sectors have no implied
// inventory order when reading the live wheel.
fn weapon_sectors(category: WheelCategory) -> &'static [usize] {
    use WheelCategory::*;
    match category {
        Sidearm => &[0, 1],
        Unarmed => &[2],
        Tool => &[3],
        Longarm | Smg | Heavy => &[6, 4],
        Melee => &[5],
        Throwable => &[7],
        _ => &[],
    }
}

pub(crate) fn single_carried_card(
    qs: &QuickSelectSnapshot,
    weapons: &WeaponSnapshot,
    current: &WeaponEntry,
) -> Option<usize> {
    // Without a caption only a one-to-one binding is safe. Never use the
    // order of carried weapons to pick between two live cards or cycle pages.
    let sectors = weapon_sectors(current.category);
    if (!current.is_unarmed && is_trunk_context(weapons))
        || weapons.weapons.iter().any(|w| {
            !w.in_trunk && w.hash != current.hash && weapon_sectors(w.category) == sectors
        })
    {
        return None;
    }
    let mut cards = sectors.iter().copied().filter(|&i| qs.target(i).is_some());
    let i = cards.next()?;
    let slot = &qs.slots[i];
    (cards.next().is_none()
        && slot.icon_texture != 0
        && slot.item_name.is_empty()
        && (slot.cycle_index, slot.cycle_total) == (1, 1))
        .then_some(i)
}

/// Builds the default 8-slot `WEAPONS` wheel clockwise from 12:00 (matching vanilla layout):
/// 0=SIDEARM (12:00), 1=SIDEARM 2 (1:30), 2=UNARMED (3:00), 3=EQUIPMENT (4:30),
/// 4=LONGARM 2 (6:00), 5=MELEE (7:30), 6=LONGARM (9:00), 7=EXPLOSIVES (10:30).
pub fn build_weapons_slots<'a>(weapons: &'a WeaponSnapshot) -> [SlotGroup<'a>; WHEEL_SLOTS] {
    let mut slots: [SlotGroup<'a>; WHEEL_SLOTS] = [
        SlotGroup { title: "SIDEARM", items: Vec::new() },
        SlotGroup { title: "SIDEARM 2", items: Vec::new() },
        SlotGroup { title: "UNARMED", items: Vec::new() },
        SlotGroup { title: "EQUIPMENT", items: Vec::new() },
        SlotGroup { title: "LONGARM 2", items: Vec::new() },
        SlotGroup { title: "MELEE", items: Vec::new() },
        SlotGroup { title: "LONGARM", items: Vec::new() },
        SlotGroup { title: "EXPLOSIVES", items: Vec::new() },
    ];

    for w in &weapons.weapons {
        let index = match weapon_sectors(w.category) {
            &[first, second] if slots[first].items.len() == 1 && slots[second].items.is_empty() => second,
            &[first, ..] => first,
            _ => 3,
        };
        slots[index].items.push(WheelSlotEntry::Weapon(w));
    }

    // In trunk context, expose owned stashed & vehicle-trunk weapons right inside their slots,
    // deduplicated against carried weapons and sorted cleanly by name. Keep unequipped LONGARM /
    // LONGARM 2 slots at `+` (Empty) at index 0 until the player scrolls & selects a trunk weapon.
    if is_trunk_context(weapons) {
        let mut stashed: Vec<&'a WeaponEntry> = weapons
            .stashed_weapons
            .iter()
            .filter(|sw| !weapons.weapons.iter().any(|cw| cw.hash == sw.hash))
            .collect();
        stashed.sort_by_key(|sw| sw.name.to_ascii_lowercase());
        let has_stashed_longarm = stashed.iter().any(|sw| {
            matches!(
                sw.category,
                WheelCategory::Longarm | WheelCategory::Smg | WheelCategory::Heavy
            )
        });
        if has_stashed_longarm {
            if slots[6].items.is_empty() {
                slots[6].items.push(WheelSlotEntry::Empty);
            }
            if slots[4].items.is_empty() {
                slots[4].items.push(WheelSlotEntry::Empty);
            }
        }
        for sw in stashed {
            match sw.category {
                WheelCategory::Sidearm => slots[0].items.push(WheelSlotEntry::Weapon(sw)),
                WheelCategory::Melee => slots[5].items.push(WheelSlotEntry::Weapon(sw)),
                WheelCategory::Tool => slots[3].items.push(WheelSlotEntry::Weapon(sw)),
                WheelCategory::Longarm | WheelCategory::Smg | WheelCategory::Heavy => {
                    slots[6].items.push(WheelSlotEntry::Weapon(sw));
                    slots[4].items.push(WheelSlotEntry::Weapon(sw));
                }
                WheelCategory::Throwable => slots[7].items.push(WheelSlotEntry::Weapon(sw)),
                _ => slots[6].items.push(WheelSlotEntry::Weapon(sw)),
            }
        }
    }

    slots
}

/// Builds the default 8-slot `ITEMS` wheel clockwise from 12:00.
pub fn build_items_slots<'a>(weapons: &'a WeaponSnapshot) -> [SlotGroup<'a>; WHEEL_SLOTS] {
    let trunk_on = is_trunk_context(weapons);
    let mut slots: [SlotGroup<'a>; WHEEL_SLOTS] = [
        SlotGroup { title: "MASK", items: Vec::new() },
        SlotGroup { title: "GEAR", items: Vec::new() },
        SlotGroup { title: "HAT", items: Vec::new() },
        SlotGroup { title: "OUTFITS", items: Vec::new() },
        SlotGroup { title: "ACCESSORY", items: Vec::new() },
        SlotGroup { title: "BODY ARMOR", items: Vec::new() },
        SlotGroup { title: "GLASSES", items: Vec::new() },
        SlotGroup { title: "SMOKES & DRUGS", items: Vec::new() },
    ];

    for it in &weapons.inventory_items {
        if it.category == WheelCategory::Outfit {
            if trunk_on {
                slots[3].items.push(WheelSlotEntry::Inventory(it));
            }
            continue;
        }
        // Car trunks do NOT expose the home wardrobe's Masks/Hats/Glasses/Watches;
        // keep wearable slots strictly to the character's carried/quick-toggle items.
        if !it.available_on_foot {
            continue;
        }
        if it.category == WheelCategory::Consumable && it.quantity <= 0 {
            continue;
        }
        match it.category {
            WheelCategory::Mask => slots[0].items.push(WheelSlotEntry::Inventory(it)),
            WheelCategory::Hat => slots[2].items.push(WheelSlotEntry::Inventory(it)),
            WheelCategory::BodyArmor => slots[5].items.push(WheelSlotEntry::Inventory(it)),
            WheelCategory::Glasses => slots[6].items.push(WheelSlotEntry::Inventory(it)),
            WheelCategory::Consumable => slots[7].items.push(WheelSlotEntry::Inventory(it)),
            // Tools live in WEAPONS -> EQUIPMENT; watches/accessories do not belong on ITEMS wheel.
            WheelCategory::Tool | WheelCategory::Accessory | _ => {}
        }
    }

    slots
}

pub struct WeaponPanel {
    pub open: bool,
    pub replace_stock_wheel: bool,
    style: WeaponStyle,
    pub tab: WheelTab,
    pub weapons_slot_idx: [usize; WHEEL_SLOTS],
    pub items_slot_idx: [usize; WHEEL_SLOTS],
    pub tab_held: bool,
    pub hovered_index: Option<usize>,
    pub tab_down_at: Option<Instant>,
    pub tab_sector_changed: bool,
    pub tab_action_fired: bool,
    pub last_equipped_weapon: Option<u32>,
    qs_prev_left_down: bool,
    qs_last_pointer: Option<(f32, f32)>,
    qs_hovered_sector: Option<usize>,
}

impl Default for WeaponPanel {
    fn default() -> Self {
        Self {
            open: false,
            replace_stock_wheel: true,
            style: WeaponStyle::RadialWheel,
            tab: WheelTab::Weapons,
            weapons_slot_idx: [0; WHEEL_SLOTS],
            items_slot_idx: [0; WHEEL_SLOTS],
            tab_held: false,
            hovered_index: None,
            tab_down_at: None,
            tab_sector_changed: false,
            tab_action_fired: false,
            last_equipped_weapon: None,
            qs_prev_left_down: false,
            qs_last_pointer: None,
            qs_hovered_sector: None,
        }
    }
}

impl WeaponPanel {
    pub fn style(&self) -> WeaponStyle {
        self.style
    }

    pub fn set_style(&mut self, style: WeaponStyle) {
        if self.style != style {
            self.style = style;
            self.hovered_index = None;
        }
    }

    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        self.tab_held = false;
        self.tab_down_at = None;
        self.tab_sector_changed = false;
        self.tab_action_fired = false;
        if !self.open {
            self.hovered_index = None;
        }
        self.open
    }

    pub fn flip_tab(&mut self) {
        self.tab = match self.tab {
            WheelTab::Weapons => WheelTab::Items,
            WheelTab::Items => WheelTab::Weapons,
        };
        self.hovered_index = None;
    }

    pub fn open_hold_for(&mut self, weapons: &WeaponSnapshot) {
        self.open = true;
        self.tab_held = true;
        self.tab_down_at = Some(Instant::now());
        self.tab_sector_changed = false;
        self.tab_action_fired = false;
        self.hovered_index = None;
        self.weapons_slot_idx[4] = 0;
        self.weapons_slot_idx[6] = 0;
        if weapons.trunk_prompt_active || weapons.trunk_door_open {
            self.tab = WheelTab::Weapons;
        }
    }

    /// Tracks the last non-unarmed weapon held so short-press `Tab` can re-draw it cleanly.
    pub fn observe_current_weapon(&mut self, current_hash: u32, unarmed_hash: u32) {
        if current_hash != 0 && current_hash != unarmed_hash && current_hash != WEAPON_UNARMED {
            self.last_equipped_weapon = Some(current_hash);
        }
    }

    /// Returns `true` when the weapon selector should be visible (and engage slow-mo / cursor).
    /// Suppresses visual flash during the first 90 ms of a `Tab` press so quick taps feel crisp.
    pub fn is_visibly_open(&self) -> bool {
        if !self.open {
            return false;
        }
        if !self.tab_held {
            return true;
        }
        self.tab_down_at
            .is_none_or(|t| t.elapsed() >= TAB_VISUAL_DELAY)
    }

    fn slot_cursor_mut(&mut self, idx: usize) -> &mut usize {
        match self.tab {
            WheelTab::Weapons => &mut self.weapons_slot_idx[idx.min(WHEEL_SLOTS - 1)],
            WheelTab::Items => &mut self.items_slot_idx[idx.min(WHEEL_SLOTS - 1)],
        }
    }

    fn scroll_slot(&mut self, slot_idx: usize, len: usize, delta: i32) {
        if len <= 1 || delta == 0 {
            return;
        }
        let cur = self.slot_cursor_mut(slot_idx);
        let cur_clamped = (*cur).min(len - 1);
        *cur = if delta > 0 {
            (cur_clamped + 1) % len
        } else if cur_clamped == 0 {
            len - 1
        } else {
            cur_clamped - 1
        };
    }

    fn quick_toggle_weapon(&mut self, weapons: &WeaponSnapshot) -> Option<WeaponCommand> {
        let unarmed_hash = weapons
            .weapons
            .iter()
            .find(|w| w.is_unarmed)
            .map(|w| w.hash)
            .unwrap_or(WEAPON_UNARMED);
        let currently_armed = weapons.current_hash != 0
            && weapons.current_hash != unarmed_hash
            && weapons.current_hash != WEAPON_UNARMED;
        if currently_armed {
            self.last_equipped_weapon = Some(weapons.current_hash);
            return Some(WeaponCommand::Equip(unarmed_hash));
        }
        let draw_target = self
            .last_equipped_weapon
            .filter(|&h| weapons.weapons.iter().any(|w| w.hash == h))
            .or_else(|| {
                weapons
                    .weapons
                    .iter()
                    .find(|w| !w.is_unarmed && !w.is_tool)
                    .map(|w| w.hash)
            })
            .or_else(|| weapons.weapons.iter().find(|w| !w.is_unarmed).map(|w| w.hash))?;
        Some(WeaponCommand::Equip(draw_target))
    }

    pub fn release_hold(&mut self, weapons: &WeaponSnapshot) -> Option<WeaponCommand> {
        let elapsed = self
            .tab_down_at
            .take()
            .map(|t| t.elapsed())
            .unwrap_or(Duration::from_secs(1));
        self.tab_held = false;
        self.open = false;
        let sector_changed = self.tab_sector_changed;
        let action_fired = self.tab_action_fired;
        self.tab_sector_changed = false;
        self.tab_action_fired = false;

        if action_fired {
            self.hovered_index = None;
            return None;
        }

        if elapsed < TAB_SHORT_PRESS_MAX && !sector_changed {
            self.hovered_index = None;
            return self.quick_toggle_weapon(weapons);
        }

        let idx = self.hovered_index.take()?;
        let (slots, cursors) = match self.tab {
            WheelTab::Weapons => (build_weapons_slots(weapons), self.weapons_slot_idx),
            WheelTab::Items => (build_items_slots(weapons), self.items_slot_idx),
        };
        let slot = slots.get(idx)?;
        if slot.items.is_empty() {
            return None;
        }
        let sub = cursors[idx.min(WHEEL_SLOTS - 1)].min(slot.items.len() - 1);
        slot.items[sub].command()
    }

    pub fn trigger_hovered_action(&mut self, weapons: &WeaponSnapshot) -> Option<WeaponCommand> {
        let idx = self.hovered_index?;
        let (slots, cursors) = match self.tab {
            WheelTab::Weapons => (build_weapons_slots(weapons), self.weapons_slot_idx),
            WheelTab::Items => (build_items_slots(weapons), self.items_slot_idx),
        };
        let slot = slots.get(idx)?;
        if slot.items.is_empty() {
            return None;
        }
        let sub = cursors[idx.min(WHEEL_SLOTS - 1)].min(slot.items.len() - 1);
        let cmd = slot.items[sub].command()?;
        self.tab_action_fired = true;
        Some(cmd)
    }

    pub fn use_medicine_slot(&mut self, weapons: &WeaponSnapshot, slot_idx: usize) -> Option<WeaponCommand> {
        let med = weapons
            .inventory_items
            .iter()
            .filter(|it| it.category == WheelCategory::Medicine && it.quantity > 0)
            .nth(slot_idx)?;
        let cmd = WheelSlotEntry::Inventory(med).command()?;
        self.tab_action_fired = true;
        Some(cmd)
    }

    pub fn select_throwable(&self, weapons: &WeaponSnapshot) -> Option<WeaponCommand> {
        let slots = build_weapons_slots(weapons);
        let thr = &slots[7];
        if thr.items.is_empty() {
            return None;
        }
        let sub = self.weapons_slot_idx[7].min(thr.items.len() - 1);
        thr.items[sub].command()
    }

    pub fn close(&mut self) {
        self.open = false;
        self.tab_held = false;
        self.tab_down_at = None;
        self.tab_sector_changed = false;
        self.tab_action_fired = false;
        self.hovered_index = None;
    }

    pub fn select_slot(&self, weapons: &WeaponSnapshot, slot: usize) -> Option<WeaponCommand> {
        weapons
            .weapons
            .get(slot)
            .map(|w| WeaponCommand::Equip(w.hash))
    }

    pub fn cycle(&self, weapons: &WeaponSnapshot, delta: i32) -> Option<WeaponCommand> {
        let len = weapons.weapons.len();
        if len <= 1 || delta == 0 {
            return None;
        }
        let cur = weapons
            .weapons
            .iter()
            .position(|w| w.hash == weapons.current_hash)
            .unwrap_or(0);
        let next = if delta > 0 {
            (cur + 1) % len
        } else if cur == 0 {
            len - 1
        } else {
            cur - 1
        };
        Some(WeaponCommand::Equip(weapons.weapons[next].hash))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_and_interact(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        layout: &HudLayout,
        theme: &ResolvedTheme,
        weapons: &WeaponSnapshot,
        interactive: bool,
    ) -> Option<WeaponCommand> {
        if !self.is_visibly_open() {
            return None;
        }
        match self.style {
            WeaponStyle::RadialWheel => {
                self.render_radial_wheel(surface, fonts, pointer, theme, weapons, interactive)
            }
            WeaponStyle::Hotbar => {
                self.render_hotbar(surface, fonts, pointer, layout, theme, weapons, interactive)
            }
        }
    }

    fn render_radial_wheel(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        weapons: &WeaponSnapshot,
        interactive: bool,
    ) -> Option<WeaponCommand> {
        let g = WheelLayout::new(surface);
        let trunk = is_trunk_context(weapons);
        let mut command = None;
        let (over_tabs, tab) = g.tabs(
            surface,
            fonts,
            theme,
            self.tab,
            pointer,
            interactive && pointer.left_pressed,
        );
        if let Some(tab) = tab {
            self.tab = tab;
            self.hovered_index = None;
        }
        let hovered_idx = if interactive {
            radial_hover_sector(
                pointer.x - g.cx,
                pointer.y - g.cy,
                g.inner,
                over_tabs || g.footer.contains(pointer.x, pointer.y),
            )
        } else {
            None
        };
        self.hovered_index = self.hovered_index.filter(|&i| i < WHEEL_SLOTS);
        if let Some(idx) = hovered_idx {
            if self.tab_held && self.hovered_index.is_some() && self.hovered_index != Some(idx) {
                self.tab_sector_changed = true;
            }
            self.hovered_index = Some(idx);
        }
        let slots = match self.tab {
            WheelTab::Weapons => build_weapons_slots(weapons),
            WheelTab::Items => build_items_slots(weapons),
        };

        // Per-slot scroll wheel cycling (when hovering a slot with >1 item).
        if interactive && pointer.wheel != 0 {
            if let Some(h_idx) = self.hovered_index {
                let len = slots[h_idx].items.len();
                if len > 1 {
                    self.scroll_slot(h_idx, len, if pointer.wheel > 0 { -1 } else { 1 });
                } else if self.tab == WheelTab::Weapons {
                    command = self.cycle(weapons, if pointer.wheel > 0 { -1 } else { 1 });
                }
            } else if self.tab == WheelTab::Weapons {
                command = self.cycle(weapons, if pointer.wheel > 0 { -1 } else { 1 });
            }
        }

        let cursors = match self.tab {
            WheelTab::Weapons => self.weapons_slot_idx,
            WheelTab::Items => self.items_slot_idx,
        };

        let display_idx = self.hovered_index
            .or_else(|| {
                slots.iter().position(|s| {
                    s.items
                        .iter()
                        .any(|e| e.is_active(weapons.current_hash, weapons.ped_armor))
                })
            })
            .unwrap_or(0);

        for (i, slot) in slots.iter().enumerate() {
            let index = cursors[i].min(slot.items.len().saturating_sub(1));
            let entry = slot.items.get(index);
            let name = entry.map_or("", WheelSlotEntry::name);
            let value = entry.map(|e| e.sublabel(weapons.ped_armor)).unwrap_or_default();
            let active = entry.is_some_and(|e| e.is_active(weapons.current_hash, weapons.ped_armor));
            g.sector(
                surface,
                fonts,
                theme,
                i,
                WheelSector {
                    selected: display_idx == i,
                    active,
                    occupied: entry.is_some(),
                    cycle: (index + 1, slot.items.len()),
                    title: name,
                    count: &value,
                    art: None,
                    monochrome: true,
                },
            );
            if pointer.left_pressed
                && hovered_idx == Some(i)
                && let Some(cmd) = entry.and_then(WheelSlotEntry::command)
            {
                command = Some(cmd);
                self.tab_action_fired = true;
            }
        }
        let slot = &slots[display_idx];
        let entry = slot
            .items
            .get(cursors[display_idx].min(slot.items.len().saturating_sub(1)));
        let value = entry.map(|e| e.sublabel(weapons.ped_armor)).unwrap_or_default();
        g.hub(
            surface,
            fonts,
            theme,
            entry.map_or(slot.title, WheelSlotEntry::name),
            &value,
            if trunk { "Trunk" } else { slot.title },
        );

        let mut meds = weapons
            .inventory_items
            .iter()
            .filter(|it| it.category == WheelCategory::Medicine && it.quantity > 0);
        let health = meds.next();
        let boost = meds.next();
        let quantity = |name: &str, item: Option<&InventoryItemEntry>| match item {
            Some(m) => format!("{name}  ×{}", m.quantity),
            None => String::new(),
        };
        let health_label = quantity("Health", health);
        let boost_label = quantity("Boost", boost);
        let at_trunk = self.tab == WheelTab::Weapons && trunk;
        let action = if at_trunk {
            "Refill Ammo"
        } else if self.tab == WheelTab::Items {
            entry.map_or("", WheelSlotEntry::action_label)
        } else {
            ""
        };
        let door = if weapons.trunk_door_open {
            "Close Trunk"
        } else {
            "Open Trunk"
        };
        let legend = draw_footer_legend(
            surface,
            g.footer,
            g.s,
            theme,
            [
                if at_trunk {
                    ("F", "", "Stow Longarms")
                } else if health.is_some() {
                    ("F", "", health_label.as_str())
                } else {
                    ("", "", "")
                },
                if boost.is_some() {
                    ("G", "", boost_label.as_str())
                } else {
                    ("", "", "")
                },
                if action.is_empty() {
                    ("", "", "")
                } else {
                    ("E", "", action)
                },
                if at_trunk {
                    ("", "", door)
                } else if slot.items.len() > 1 {
                    ("Scroll", "", "Cycle")
                } else {
                    ("", "", "")
                },
                ("", "", "Hotbar  >"),
            ],
        );
        if interactive
            && pointer.left_pressed
            && let Some(index) = legend.iter().position(|r| r.contains(pointer.x, pointer.y))
        {
            let selected = match index {
                0 if at_trunk => Some(WeaponCommand::StowLongarms),
                0 | 1 => self.use_medicine_slot(weapons, index),
                2 if at_trunk => Some(WeaponCommand::TakeAmmoPack),
                2 if self.tab == WheelTab::Items => entry.and_then(WheelSlotEntry::command),
                3 if at_trunk => Some(WeaponCommand::ToggleTrunkDoor),
                4 => {
                    self.set_style(WeaponStyle::Hotbar);
                    None
                }
                _ => None,
            };
            if selected.is_some() {
                command = selected;
                self.tab_action_fired = true;
            }
        }
        command
    }

    pub fn qs_prev_left_down(&self) -> bool {
        self.qs_prev_left_down
    }
    pub fn sync_qs_left_down(&mut self, down: bool) {
        self.qs_prev_left_down = down;
    }

    /// The engine owns slot membership, selection, cycling and release. Every frame, including
    /// closed and tab-change frames, replaces the complete generation-scoped artwork list.
    #[allow(clippy::too_many_arguments)]
    pub fn render_from_quick_select(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        left_down: bool,
        theme: &ResolvedTheme,
        qs: &QuickSelectSnapshot,
        prompts: &PromptsBarSnapshot,
        generation: u64,
        color_icons: bool,
        trunk: bool,
    ) -> WheelFrame {
        let pressed = pointer.left_pressed || (left_down && !self.qs_prev_left_down);
        self.qs_prev_left_down = left_down;
        let mut frame = WheelFrame::default();
        if !qs.open {
            self.qs_last_pointer = None;
            self.qs_hovered_sector = None;
            return frame;
        }
        let previous_hover = self.qs_hovered_sector;
        frame.anchors.reserve(qs.slots.len()+qs.medicine.len());
        let g = WheelLayout::new(surface);
        let tab = match qs.tab {
            QuickSelectTab::Items => WheelTab::Items,
            QuickSelectTab::Weapons => WheelTab::Weapons,
        };
        let (over_tabs, clicked) = g.tabs(surface, fonts, theme, tab, pointer, pressed);
        let switching = clicked.is_some_and(|next| next != tab);
        if switching {
            self.qs_hovered_sector = None;
        }
        let controls = over_tabs || g.footer.contains(pointer.x, pointer.y);
        // Only sync hover -> native focus when the pointer actually moves so keyboard/gamepad
        // navigation and cold-open selection are never overwritten by a stationary cursor.
        let moved = self
            .qs_last_pointer
            .is_some_and(|(lx, ly)| (pointer.x - lx).hypot(pointer.y - ly) > 1.5);
        if self.qs_last_pointer.is_none() || moved {
            self.qs_last_pointer = Some((pointer.x, pointer.y));
        }
        let pointer_sector = if !controls {
            radial_hover_sector(pointer.x - g.cx, pointer.y - g.cy, g.inner * 0.65, false)
        } else {
            None
        };
        if moved && !switching {
            if pointer_sector != self.qs_hovered_sector {
                self.qs_hovered_sector = pointer_sector;
                if let Some(idx) = pointer_sector
                    && qs.selected_slot != Some(idx)
                {
                    frame.focus_slot = Some(idx);
                }
            }
        } else if controls {
            self.qs_hovered_sector = None;
        }
        frame.cancel_activation = pressed || self.qs_hovered_sector != previous_hover;
        let selected = WheelSelection::resolve(qs, trunk);
        let display_selected = self.qs_hovered_sector.or_else(|| selected.as_ref().map(|s| s.target.index));
        if pressed && !controls && let Some(click_idx) = pointer_sector {
            if tab == WheelTab::Items {
                if let Some(target) = qs.target(click_idx) {
                    let already_selected_blocked = selected
                        .as_ref()
                        .is_some_and(|s| s.target.index == click_idx && !s.slot.can_accept);
                    if !already_selected_blocked {
                        frame.action = Some(QuickSelectAction::ActivateItem(target));
                    }
                }
            } else if selected
                .as_ref()
                .is_some_and(|s| s.target.index == click_idx && s.slot.can_accept)
                && let Some(target) = qs.target(click_idx)
            {
                frame.action = Some(QuickSelectAction::ActivateItem(target));
            } else if qs.selected_slot != Some(click_idx) {
                self.qs_hovered_sector = Some(click_idx);
                frame.focus_slot = Some(click_idx);
            }
        }
        for (i, slot) in qs.slots.iter().enumerate() {
            let name = if !slot.item_name.is_empty() {
                slot.item_name.as_str()
            } else if !slot.icon_kind.is_empty() {
                slot.icon_kind.as_str()
            } else {
                &format!("Slot {}", i + 1)
            };
            let icon_kind = if !slot.icon_kind.is_empty() {
                slot.icon_kind.as_str()
            } else {
                sector_silhouette(qs.tab, i)
            };
            let art = if slot.occupied {
                frame.artwork(
                    surface,
                    g.icon(i),
                    generation,
                    slot.icon_node_ptr,
                    icon_kind,
                    color_icons,
                )
            } else {
                None
            };
            if matches!(art, Some(Artwork::Native))
                && slot.icon_texture != 0
                && let Some(anchor) = frame.anchors.last_mut()
            {
                anchor.expected_texture = Some(slot.icon_texture);
            }
            let selected_is_i = display_selected == Some(i);
            g.sector(
                surface,
                fonts,
                theme,
                i,
                WheelSector {
                    occupied: slot.occupied || art.is_some(),
                    selected: selected_is_i,
                    active: slot.equipped,
                    cycle: (slot.cycle_index as usize, slot.cycle_total as usize),
                    title: name,
                    count: slot_count(slot),
                    art,
                    monochrome: !color_icons,
                },
            );
        }
        let (title, value, subtitle) = selected
            .as_ref()
            .map_or_else(|| neutral_hub(qs), WheelSelection::hub);
        let unnamed;
        let title = if title.is_empty()
            && let Some(s) = &selected
        {
            unnamed = format!("Slot {}", s.target.index + 1);
            &unnamed
        } else {
            title
        };
        g.hub(surface, fonts, theme, title, value, subtitle);
        let s = g.s;
        let mut x = g.footer.x;
        let legend_x = g.footer.x + g.footer.w * MEDICINE_SHARE;
        draw_hairline(surface, x, g.footer.y - 7. * s, legend_x - x, theme);
        for (i, med) in qs.medicine.iter().enumerate() {
            if !med.present {
                continue;
            }
            let (key, label, id) = if i == 0 {
                ("F", "Health", "medkit")
            } else {
                ("G", "Boost", "boost")
            };
            let text = format!("{label}  {}", med.qty_text);
            let width = surface.measure(&text, body_scale(surface, MEDICINE_PX * s)).0;
            let group = MedicineLayout::new(g.footer, x, s, width);
            x += group.bounds.w + MEDICINE_GAP * s;
            let clickable = i == 0 && med.qty_text.trim().parse::<u32>().is_ok_and(|qty| qty > 0);
            let hover = clickable && group.bounds.contains(pointer.x, pointer.y);
            // Native artwork composites below all overlay fills. Leave the entire
            // shortcut unboxed, including the padding on both sides of the icon.
            draw_keycap(surface, group.key, key, s, theme);
            let art_rect = if med.icon_node_ptr != 0 {
                let comp = if i == 0 {
                    NATIVE_MEDICINE_X_COMP_HEALTH
                } else {
                    NATIVE_MEDICINE_X_COMP_BOOST
                };
                Rect {
                    x: group.icon.x - comp * s,
                    ..group.icon
                }
            } else {
                group.icon
            };
            if let Some(art) = frame.artwork(surface, art_rect, generation, med.icon_node_ptr, id, color_icons) {
                let draw_rect = if !color_icons {
                    let dh = 34. * s;
                    let dw = dh * 1.6;
                    let cx = group.icon.x + group.icon.w * 0.5;
                    let cy = group.icon.y + group.icon.h * 0.5;
                    Rect::new(cx - dw * 0.5, cy - dh * 0.5, dw, dh)
                } else {
                    group.icon
                };
                art.draw(surface, draw_rect, theme.text_primary);
            }
            let shadow = Rect { y: group.label.y + s, ..group.label };
            body(surface, shadow, &text, MEDICINE_PX * s, MATTE, 0);
            body(
                surface,
                group.label,
                &text,
                MEDICINE_PX * s,
                if hover { theme.accent } else { theme.text_primary },
                0,
            );
            if pressed && hover {
                frame.action = Some(QuickSelectAction::UseHealth);
            }
        }
        let legend = Rect::new(legend_x, g.footer.y, g.footer.w * (1. - MEDICINE_SHARE), g.footer.h);
        let bindings = selected
            .as_ref()
            .map_or([("", "", ""); 2], |s| s.hints(qs, prompts));
        draw_footer_legend(surface, legend, g.s, theme, bindings);
        if switching {
            frame.action = Some(QuickSelectAction::ToggleTab);
            frame.anchors.clear();
        }
        frame
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hotbar(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        layout: &HudLayout,
        theme: &ResolvedTheme,
        weapons: &WeaponSnapshot,
        interactive: bool,
    ) -> Option<WeaponCommand> {
        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);
        let rect = if let Some(elem) = layout.find("weapon_panel") {
            if !elem.visible {
                return None;
            }
            Rect::from_array(elem.screen_rect_px(sw, sh))
        } else {
            Rect::new((sw - 720.0) * 0.5, sh - 156.0, 720.0, 128.0)
        };

        let subtitle = format!("{} Carried  |  Scroll / Click / 0-9", weapons.weapons.len());
        let show_bg = layout
            .find("weapon_panel")
            .is_none_or(|e| e.effective_background(theme.hud_widget_backgrounds));
        draw_panel_shell_ex(surface, fonts, rect, "PC WEAPON HOTBAR", &subtitle, theme, show_bg);

        let sw_r = Rect::new(rect.x + 196.0, rect.y + 8.0, 86.0, 24.0);
        let sw_hov = interactive && sw_r.contains(pointer.x, pointer.y);
        draw_button(surface, sw_r, "-> Wheel", false, sw_hov, true, theme);
        if interactive && pointer.left_pressed && sw_hov {
            self.set_style(WeaponStyle::RadialWheel);
        }

        let pad = 12.0;
        let ix = rect.x + pad;
        let iw = rect.w - pad * 2.0;
        let cy = rect.y + 48.0;
        let ch = (rect.y + rect.h - 12.0 - cy).max(52.0);

        if !weapons.ready || weapons.weapons.is_empty() {
            surface.text(
                ix + iw * 0.5,
                cy + ch * 0.35,
                "Waiting for player weapon inventory...",
                0.82,
                theme.text_muted.to_array(),
                1,
            );
            return None;
        }

        let mut command = None;
        if interactive && pointer.wheel != 0 {
            command = self.cycle(weapons, if pointer.wheel > 0 { -1 } else { 1 });
        }

        let count = weapons.weapons.len().min(9);
        let gap = 7.0;
        let card_w = (iw - gap * (count as f32 - 1.0)) / count as f32;
        let r_corner = (theme.corner_radius * 0.65).min(10.0);

        for (i, w) in weapons.weapons.iter().take(count).enumerate() {
            let cr = Rect::new(ix + i as f32 * (card_w + gap), cy, card_w, ch);
            let hovered = interactive && cr.contains(pointer.x, pointer.y);
            let equipped = w.hash == weapons.current_hash;

            let bg = if equipped {
                crate::ui_kit::ACTIVE_ROW
            } else if hovered {
                crate::ui_kit::wash(theme)
            } else {
                theme.surface_alt.with_alpha(0.82)
            };
            let border = if equipped {
                crate::ui_kit::BONE
            } else if hovered {
                ColorRgba::new(133. / 255., 129. / 255., 122. / 255., 1.0)
            } else {
                theme.surface_border
            };

            surface.rect(cr.x, cr.y, cr.w, cr.h, bg.to_array(), r_corner);
            surface.outline(
                cr.x,
                cr.y,
                cr.w,
                cr.h,
                border.to_array(),
                r_corner,
                1.0,
            );
            if equipped {
                surface.rect(cr.x, cr.y, cr.w, 3.0, crate::ui_kit::BONE.to_array(), 0.0);
            }

            let badge = format!("{i}");
            let badge_r = Rect::new(cr.x + 6.0, cr.y + 7.0, 20.0, 18.0);
            if equipped {
                surface.rect(badge_r.x, badge_r.y, badge_r.w, badge_r.h, crate::ui_kit::BONE.to_array(), 1.0);
            } else {
                surface.outline(badge_r.x, badge_r.y, badge_r.w, badge_r.h, theme.text_muted.with_alpha(0.58).to_array(), 1.0, 1.0);
            }
            crate::ui_kit::body(
                surface,
                badge_r,
                &badge,
                12.0,
                if equipped { theme.surface_bg } else { theme.text_muted },
                1,
            );

            crate::ui_kit::body(
                surface,
                Rect::new(cr.x + 4.0, cr.y + ch * 0.32, (cr.w - 8.0).max(0.0), 20.0),
                &w.name,
                13.0,
                if equipped { crate::ui_kit::BONE } else { theme.text_primary },
                1,
            );

            let ammo_str = if w.is_unarmed {
                "Holster".to_owned()
            } else if w.ammo >= 0 {
                format!("{}", w.ammo)
            } else {
                "Ready".to_owned()
            };
            crate::ui_kit::body(
                surface,
                Rect::new(cr.x + 4.0, cr.y + ch - 21.0, (cr.w - 8.0).max(0.0), 18.0),
                &ammo_str,
                12.0,
                if equipped { theme.accent } else { theme.text_muted },
                1,
            );

            if interactive && hovered {
                self.hovered_index = Some(i);
                if pointer.left_pressed {
                    command = Some(WeaponCommand::Equip(w.hash));
                }
            }
        }

        command
    }
}

#[derive(Default)]
pub struct WheelFrame {
    pub anchors: Vec<NativeArtworkAnchor>,
    pub action: Option<QuickSelectAction>,
    pub focus_slot: Option<usize>,
    pub cancel_activation: bool,
}

impl WheelFrame {
    fn artwork(
        &mut self,
        ov: &Overlay,
        r: Rect,
        generation: u64,
        node_ptr: usize,
        kind: &str,
        color: bool,
    ) -> Option<Artwork> {
        if !color
            && let Some((index, (_, bytes))) = crate::theme::CROSS_FILES
                .iter()
                .enumerate()
                .find(|(_, (file, _))| file.strip_suffix(".png") == Some(kind))
        {
            let key = u64::from_be_bytes(*b"VIUIwhl\0") + index as u64;
            return Some(Artwork::Silhouette(key, bytes));
        }
        if node_ptr == 0 || !is_canonical_ptr(node_ptr) || self.anchors.iter().any(|a| a.node_ptr == node_ptr) {
            return None;
        }
        let dest = Rect::new(r.x / ov.width, r.y / ov.height, r.w / ov.width, r.h / ov.height);
        if !crate::vehicle_menu::valid_rect(dest) {
            return None;
        }
        // The bridge uses WheelIcon for both medicine and sector images. No pointer crosses
        // into script state. The publisher revalidates type, owner, ancestry and generation.
        self.anchors.push(NativeArtworkAnchor {
            kind: NativeArtwork::WheelIcon,
            generation,
            node_ptr,
            expected_texture: None,
            keep_native_transform: false,
            dest,
            alpha: 1.,
        });
        Some(Artwork::Native)
    }
}

enum Artwork {
    Native,
    Silhouette(u64, &'static [u8]),
}

impl Artwork {
    fn draw(self, ov: &Overlay, r: Rect, tint: ColorRgba) -> bool {
        match self {
            Self::Native => true,
            Self::Silhouette(key, bytes) => {
                // Preserve the bundled 384x240 (1.6:1) silhouette aspect ratio.
                const ASPECT: f32 = 384.0 / 240.0;
                let (w, h) = if r.w / r.h.max(1.) > ASPECT {
                    (r.h * ASPECT, r.h)
                } else {
                    (r.w, r.w / ASPECT)
                };
                let x = r.x + (r.w - w) * 0.5;
                let y = r.y + (r.h - h) * 0.5;
                let draw = || ov.image_draw_memory(key, x, y, w, h, tint.to_array(), false);
                draw() || (ov.image_load_memory(key, bytes).is_some() && draw())
            }
        }
    }
}

fn sector_silhouette(tab: QuickSelectTab, index: usize) -> &'static str {
    match tab {
        QuickSelectTab::Weapons => match index {
            0 | 1 => "pistol",
            2 => "unarmed",
            3 => "equipment",
            4 | 6 => "rifle",
            5 => "melee",
            7 => "explosive",
            _ => "equipment",
        },
        QuickSelectTab::Items => match index {
            0 => "mask",
            1 => "gear",
            2 => "hat",
            3 => "outfit",
            4 => "accessory",
            5 => "armor",
            6 => "glasses",
            7 => "smokes",
            _ => "gear",
        },
    }
}

// A neutral hub is informational only. Never promote it to a release target,
// an outer rim, or an actionable selection.
fn neutral_hub(qs: &QuickSelectSnapshot) -> (&str, &str, &str) {
    let mut equipped = qs.slots.iter().filter(|slot| slot.occupied && slot.equipped);
    let only = equipped.next().filter(|_| equipped.next().is_none());
    match qs.tab {
        QuickSelectTab::Weapons => {
            let name = if qs.in_hand.is_empty() {
                only.map_or("", |slot| slot.item_name.as_str())
            } else {
                &qs.in_hand
            };
            if name.is_empty() {
                ("Weapons", "", "")
            } else {
                (name, only.map_or("", slot_count), "In Hand")
            }
        }
        QuickSelectTab::Items => match only.filter(|slot| !slot.item_name.is_empty()) {
            Some(slot) => (&slot.item_name, slot_count(slot), "Equipped"),
            None => ("Items", "", ""),
        },
    }
}

struct WheelSelection<'a> {
    target: QuickSelectTarget,
    slot: &'a QuickSelectSlot,
    trunk: bool,
}

impl<'a> WheelSelection<'a> {
    fn resolve(qs: &'a QuickSelectSnapshot, trunk: bool) -> Option<Self> {
        let target = qs.selection()?;
        Some(Self {
            target,
            slot: &qs.slots[target.index],
            trunk,
        })
    }

    fn hub(&self) -> (&'a str, &'a str, &'a str) {
        let slot = self.slot;
        let count = slot_count(slot);
        let subtitle = if self.trunk {
            "Trunk"
        } else if !slot.subtitle.is_empty() && slot.subtitle != count {
            &slot.subtitle
        } else if slot.equipped {
            "Equipped"
        } else {
            ""
        };
        let name = if !slot.item_name.is_empty() {
            &slot.item_name
        } else {
            &slot.icon_kind
        };
        (name, count, subtitle)
    }

    fn hints(
        &self,
        qs: &QuickSelectSnapshot,
        prompts: &'a PromptsBarSnapshot,
    ) -> [(&'a str, &'a str, &'a str); 2] {
        let mut hints = [("", "", ""); 2];
        // Require both a live wheel caption and its bound, drawn E action.
        // Never promote an unrelated world prompt or an unbound caption.
        if let Some(entry) = prompts.entries.iter().find(|p| {
            p.keys.iter().any(|key| key == "E")
                && p.action_hashes.iter().any(|&a| a != 0)
                && !p.label.is_empty()
                && qs.prompts.contains(&p.label)
        }) {
            hints[0] = ("E", "", &entry.label);
        }
        if self.slot.cycle_total > 1 {
            hints[1] = ("Scroll", "", "Cycle");
        }
        hints
    }
}

const MEDICINE_PX: f32 = 16.;
const MEDICINE_SHARE: f32 = 0.41;
const MEDICINE_GAP: f32 = 28.;
// Live 1280x720 captures show native medicine sprites rendering ~15-21px right
// of their anchor box center; split per slot for optical symmetry.
const NATIVE_MEDICINE_X_COMP_HEALTH: f32 = 20.5;
const NATIVE_MEDICINE_X_COMP_BOOST: f32 = 14.5;

struct MedicineLayout {
    bounds: Rect,
    key: Rect,
    icon: Rect,
    label: Rect,
}

impl MedicineLayout {
    fn new(footer: Rect, x: f32, s: f32, text_width: f32) -> Self {
        let cy = footer.y + footer.h * 0.5;
        let key = Rect::new(x, cy - 11.5 * s, 24. * s, 23. * s);
        let icon = Rect::new(key.x + key.w + 8. * s, cy - 18. * s, 36. * s, 36. * s);
        let label_x = icon.x + icon.w + 8. * s;
        let budget = (footer.w * MEDICINE_SHARE - MEDICINE_GAP * s) * 0.5 - (label_x - x);
        let width = text_width.ceil().min(budget).max(0.);
        Self {
            bounds: Rect::new(x, footer.y, label_x + width - x, footer.h),
            key,
            icon,
            label: Rect::new(label_x, footer.y, width, footer.h),
        }
    }
}

fn slot_value(slot: &QuickSelectSlot) -> &str {
    // The snapshot appends cycle metadata to the value in parentheses.
    if slot.cycle_total > 1 {
        slot.sublabel.split('(').next().unwrap_or("").trim()
    } else {
        slot.sublabel.trim()
    }
}

fn slot_count(slot: &QuickSelectSlot) -> &str {
    let value = slot_value(slot);
    if value.chars().any(|c| c.is_ascii_digit()) {
        value
    } else {
        &slot.count_text
    }
}

const MATTE: ColorRgba = ColorRgba::new(17. / 255., 17. / 255., 16. / 255., 232. / 255.);
const SMOKE_ALPHA: f32 = 0.21;
// Keep a dark underprint even under linear-light compositing on a white scene.
const COUNTER_UNDERPRINT: f32 = 0.72;

struct WheelSector<'a> {
    selected: bool,
    active: bool,
    occupied: bool,
    cycle: (usize, usize),
    title: &'a str,
    count: &'a str,
    art: Option<Artwork>,
    monochrome: bool,
}

struct WheelLayout {
    cx: f32,
    cy: f32,
    s: f32,
    inner: f32,
    outer: f32,
    footer: Rect,
}

pub(crate) fn wheel_footer(ov: &Overlay) -> Rect {
    WheelLayout::new(ov).footer
}

impl WheelLayout {
    fn new(ov: &Overlay) -> Self {
        let grid = EditorialGrid::new(ov.width, ov.height);
        let s = grid.scale.min(ov.height / 720.).min(ov.width / 680.);
        // Keep 74 reference pixels below the legend for the HUD prompt stack.
        let footer = Rect::new(grid.content_x, ov.height - 110. * s, grid.content_w, 36. * s);
        Self {
            cx: ov.width * 0.5,
            cy: ov.height * 0.5,
            s,
            inner: 96. * s,
            outer: 234. * s,
            footer,
        }
    }
    fn icon(&self, index: usize) -> Rect {
        // Fit the whole native node inside its wedge, including diagonal
        // corners. Keep the outer end clear for the backed counter.
        let (x, y) = self.art_center(index);
        let w = 112. * self.s;
        Rect::new(x - w * 0.5, y - 36. * self.s, w, 72. * self.s)
    }
    fn art_center(&self, index: usize) -> (f32, f32) {
        let (sin, cos) = sector_angle(index).sin_cos();
        let (x, y) = match index {
            0 | 4 => (0., sin * 172.),
            2 | 6 => (cos * 166., -8.),
            _ => (cos.signum() * 118., sin.signum() * 110.),
        };
        (self.cx + x * self.s, self.cy + y * self.s)
    }
    fn counter(&self, index: usize, text_width: f32) -> Rect {
        let (x, y) = self.art_center(index);
        let dy = if matches!(index, 0 | 1 | 7) { -47. } else { 47. };
        let w = (text_width.ceil() + 14. * self.s).min(84. * self.s);
        Rect::new(x - w * 0.5, y + (dy - 10.) * self.s, w, 20. * self.s)
    }
    fn pip(&self, index: usize) -> (f32, f32) {
        let (sin, cos) = sector_angle(index).sin_cos();
        let d = self.inner + 5. * self.s;
        (self.cx + cos * d, self.cy + sin * d)
    }
    fn tabs(
        &self,
        ov: &Overlay,
        fonts: &mut CustomFontCache,
        t: &ResolvedTheme,
        current: WheelTab,
        p: PointerFrame,
        pressed: bool,
    ) -> (bool, Option<WheelTab>) {
        draw_directional_scrim(ov, t, Scrim::Wheel);
        let s = self.s;
        let y = self.cy - self.outer - 68. * s;
        let key = Rect::new(self.cx - 148. * s, y + 6. * s, 24. * s, 23. * s);
        draw_keycap(ov, key, "R", s, t);
        let mut over = key.contains(p.x, p.y);
        let mut next = if over && pressed {
            Some(if current == WheelTab::Weapons {
                WheelTab::Items
            } else {
                WheelTab::Weapons
            })
        } else {
            None
        };
        for (i, (tab, label)) in [(WheelTab::Weapons, "WEAPONS"), (WheelTab::Items, "ITEMS")]
            .into_iter()
            .enumerate()
        {
            let r = Rect::new(self.cx + (i as f32 - 1.) * 118. * s, y, 112. * s, 36. * s);
            let hover = r.contains(p.x, p.y);
            over |= hover;
            if hover && pressed {
                next = Some(tab);
            }
            if hover {
                draw_wayfinding_bar(ov, r, wash(t));
            }
            display(
                ov,
                fonts,
                r,
                label,
                28. * s,
                if current == tab || hover {
                    t.text_primary
                } else {
                    t.text_muted
                },
                1,
            );
            if tab == current {
                draw_wayfinding_bar(ov, Rect::new(r.x, r.y + r.h, r.w, 3. * s), t.accent);
            }
        }
        (over, next)
    }

    fn sector(
        &self,
        ov: &Overlay,
        fonts: &mut CustomFontCache,
        t: &ResolvedTheme,
        i: usize,
        slot: WheelSector,
    ) {
        let angle = sector_angle(i);
        let (x, y) = self.art_center(i);
        let s = self.s;
        let icon = self.icon(i);
        if slot.monochrome {
            let fill = if slot.occupied && slot.selected {
                ColorRgba::new(0.24, 0.22, 0.19, 0.94)
            } else if slot.occupied {
                MATTE.with_alpha(0.86)
            } else {
                t.surface_bg.with_alpha(0.32)
            };
            self.arc(ov, angle, self.inner, fill, false);
            if slot.occupied && slot.selected {
                self.arc(ov, angle, self.inner, t.accent.with_alpha(0.20), false);
            }
        } else if !slot.occupied {
            // Native color images composite below the overlay; smoke only empty wedges.
            self.arc(ov, angle, self.inner, t.surface_bg.with_alpha(SMOKE_ALPHA), false);
        }
        let a = angle - TAU / 16.;
        ov.line(
            self.cx + a.cos() * self.inner,
            self.cy + a.sin() * self.inner,
            self.cx + a.cos() * self.outer,
            self.cy + a.sin() * self.outer,
            BONE.with_alpha(0.30).to_array(),
            1.,
        );
        if slot.selected {
            let outer_w = if slot.monochrome { 4.5 } else { 5.0 };
            self.arc(ov, angle, self.outer - outer_w * s, t.accent.with_alpha(1.), true);
            let inner_w = if slot.monochrome { 2.5 } else { 3.0 };
            self.arc_band(ov, angle, self.inner, self.inner + inner_w * s, t.accent.with_alpha(0.92));
        } else if slot.occupied {
            self.arc(ov, angle, self.outer - 1.5 * s, BONE.with_alpha(0.24), false);
        }
        if slot.active {
            let (px, py) = self.pip(i);
            ov.circle(px, py, 7. * s, MATTE.to_array(), 0.);
            ov.circle(px, py, 4.8 * s, BONE.to_array(), 0.);
        }
        if !slot.occupied {
            return;
        }
        let art_tint = if slot.monochrome && !slot.selected {
            t.text_primary.with_alpha(0.72)
        } else {
            t.text_primary
        };
        if !slot.art.is_some_and(|art| art.draw(ov, icon, art_tint)) {
            let label = Rect::new(x - 52. * s, y - 17. * s, 104. * s, 34. * s);
            ov.rect(label.x, label.y, label.w, label.h, MATTE.to_array(), 3. * s);
            display(
                ov,
                fonts,
                label,
                slot.title,
                23. * s,
                t.text_primary,
                1,
            );
        }
        if !slot.count.is_empty() {
            let advance = figure_advances(ov, figure_scale(ov, 14. * s));
            let width = slot.count.chars().map(advance).sum();
            let band = self.counter(i, width);
            ov.rect(
                band.x,
                band.y,
                band.w,
                band.h,
                MATTE.with_alpha(COUNTER_UNDERPRINT).to_array(),
                6. * s,
            );
            ov.rect(band.x, band.y, band.w, band.h, MATTE.to_array(), 6. * s);
            tabular(ov, band, slot.count, 14. * s, BONE);
        }
        let (index, total) = slot.cycle;
        if total > 1 {
            let cy = y + if matches!(i, 0 | 1 | 7) { 29. } else { -29. } * s;
            ov.rect(
                x - 34. * s,
                cy - 7. * s,
                68. * s,
                14. * s,
                MATTE.to_array(),
                5. * s,
            );
            let pitch = (58. / total as f32).min(9.) * s;
            if pitch < 3. * s {
                body(
                    ov,
                    Rect::new(x - 44. * s, cy - 7. * s, 88. * s, 14. * s),
                    &format!("{index}/{total}"),
                    11. * s,
                    t.text_muted,
                    1,
                );
            } else {
                for j in 0..total {
                    let dx = (j as f32 - (total - 1) as f32 * 0.5) * pitch;
                    let active = j + 1 == index;
                    ov.circle(
                        x + dx,
                        cy,
                        (pitch * 0.38).min(2.4 * s),
                        t.text_primary.to_array(),
                        if active { 0. } else { 1. },
                    );
                }
            }
        }
    }

    fn arc(&self, ov: &Overlay, angle: f32, inner: f32, color: ColorRgba, tick: bool) {
        let (vertices, indices) = self.arc_mesh(angle, inner, color, tick);
        ov.draw_mesh(0, &vertices, &indices);
    }

    fn arc_band(&self, ov: &Overlay, angle: f32, inner: f32, outer: f32, color: ColorRgba) {
        let span = TAU / 16.;
        let steps = 16;
        let [r, g, b, a_col] = color.to_array();
        let mut vertices = Vec::with_capacity((steps + 1) * 2);
        let mut indices = Vec::with_capacity(steps * 6);
        for i in 0..=steps {
            let a = angle - span + (i as f32 / steps as f32) * span * 2.;
            let (sin, cos) = a.sin_cos();
            vertices.push(MeshVertex {
                x: self.cx + cos * inner,
                y: self.cy + sin * inner,
                u: 0.,
                v: 0.,
                r,
                g,
                b,
                a: a_col,
            });
            vertices.push(MeshVertex {
                x: self.cx + cos * outer,
                y: self.cy + sin * outer,
                u: 0.,
                v: 0.,
                r,
                g,
                b,
                a: a_col,
            });
        }
        for i in 0..steps as u32 {
            let base = i * 2;
            indices.extend([base, base + 1, base + 2, base + 1, base + 3, base + 2]);
        }
        ov.draw_mesh(0, &vertices, &indices);
    }

    fn arc_mesh(&self, angle: f32, inner: f32, color: ColorRgba, tick: bool) -> (Vec<MeshVertex>, Vec<u32>) {
        const STEPS: u32 = 40;
        let mut vertices = Vec::with_capacity((STEPS as usize + 1) * 2);
        let mut indices = Vec::with_capacity(STEPS as usize * 6);
        for i in 0..=STEPS {
            let u = i as f32 / STEPS as f32 - 0.5;
            let (sin, cos) = (angle + u * TAU / 8.).sin_cos();
            // The arc's own outside edge rises to the tick and back. Both
            // slopes share the strip's vertices all the way to the tip.
            let rise = if tick {
                (1. - u.abs() * 20.).max(0.) * 7. * self.s
            } else {
                0.
            };
            for radius in [inner, self.outer + rise] {
                vertices.push(MeshVertex {
                    x: self.cx + cos * radius,
                    y: self.cy + sin * radius,
                    u: 0.,
                    v: 0.,
                    r: color.r,
                    g: color.g,
                    b: color.b,
                    a: color.a,
                });
            }
            if i < STEPS {
                let k = i * 2;
                indices.extend_from_slice(&[k, k + 1, k + 3, k, k + 3, k + 2]);
            }
        }
        (vertices, indices)
    }

    fn hub(
        &self,
        ov: &Overlay,
        fonts: &mut CustomFontCache,
        t: &ResolvedTheme,
        name: &str,
        count: &str,
        subtitle: &str,
    ) {
        let s = self.s;
        ov.circle(
            self.cx,
            self.cy,
            self.inner,
            t.surface_bg.with_alpha(0.97).to_array(),
            0.,
        );
        ov.circle(
            self.cx,
            self.cy,
            self.inner,
            t.surface_border.with_alpha(0.6).to_array(),
            1.,
        );
        let y = self.cy - if count.is_empty() { 26. * s } else { 48. * s };
        display(
            ov,
            fonts,
            Rect::new(self.cx - 81. * s, y, 162. * s, 38. * s),
            name,
            31. * s,
            t.text_primary,
            1,
        );
        if !count.is_empty() {
            tabular(
                ov,
                Rect::new(self.cx - 84. * s, self.cy - 9. * s, 168. * s, 38. * s),
                count,
                26. * s,
                t.text_primary,
            );
        }
        body(
            ov,
            Rect::new(
                self.cx - 76. * s,
                y + if count.is_empty() { 40. * s } else { 82. * s },
                152. * s,
                22. * s,
            ),
            subtitle,
            13. * s,
            t.text_muted,
            1,
        );
    }
}

fn sector_angle(i: usize) -> f32 {
    -FRAC_PI_2 + i as f32 * TAU / WHEEL_SLOTS as f32
}

fn figure_advances(ov: &Overlay, scale: f32) -> impl Fn(char) -> f32 + '_ {
    let digit = ov.measure("0", scale).0;
    move |ch: char| {
        if ch.is_ascii_digit() {
            digit
        } else {
            ov.measure(ch.encode_utf8(&mut [0; 4]), scale).0
        }
    }
}

// Equal digit advances without caching a new whole line for every ammo change.
fn tabular(ov: &Overlay, r: Rect, value: &str, px: f32, c: ColorRgba) {
    let scale = figure_scale(ov, px);
    if !value
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '/' | '|' | '×' | 'x'))
    {
        body(ov, r, value, px, c, 1);
        return;
    }
    let advance = figure_advances(ov, scale);
    let total = value.chars().map(&advance).sum::<f32>();
    if total > r.w {
        body(ov, r, value, px * r.w / total, c, 1);
        return;
    }
    let mut x = r.x + (r.w - total) * 0.5;
    let y = r.y + (r.h - ov.measure("0", scale).1) * 0.5;
    for ch in value.chars() {
        let w = advance(ch);
        ov.text(
            x + w * 0.5,
            y,
            ch.encode_utf8(&mut [0; 4]),
            scale,
            c.to_array(),
            1,
        );
        x += w;
    }
}

/// Returns the hovered radial sector `0..WHEEL_SLOTS` without an outer radius cap so flicking
/// toward screen edges/corners always selects the intended wedge.
pub fn radial_hover_sector(
    dx: f32,
    dy: f32,
    inner_r: f32,
    blocked_by_controls: bool,
) -> Option<usize> {
    if blocked_by_controls {
        return None;
    }
    let dist = (dx * dx + dy * dy).sqrt();
    (dist >= inner_r * 0.58).then(|| angle_to_sector(dx, dy, WHEEL_SLOTS))
}

/// Maps a `(dx, dy)` vector from ring center to sector index `0..count` (sector 0 at 12 o'clock).
pub fn angle_to_sector(dx: f32, dy: f32, count: usize) -> usize {
    if count <= 1 {
        return 0;
    }
    let span = TAU / count as f32;
    let mut a = dy.atan2(dx) + FRAC_PI_2 + span * 0.5;
    a = a.rem_euclid(TAU);
    ((a / span).floor() as usize).min(count - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotbar_ninth_slot_cannot_carry_into_the_center_of_the_wheel() {
        let ov = crate::svg_atlas::tests::test_overlay();
        let layout = HudLayout::default();
        let bar = Rect::from_array(layout.find("weapon_panel").unwrap().screen_rect_px(ov.width, ov.height));
        let theme = crate::theme::ThemePack::editorial().resolve();
        let mut fonts = CustomFontCache::default();
        let weapons = WeaponSnapshot {
            ready: true,
            weapons: (1..=9).map(|id| mk_weapon(id, "Sidearm", WheelCategory::Sidearm, false, false, false)).collect(),
            ..Default::default()
        };
        let mut panel = WeaponPanel { open: true, hovered_index: Some(2), ..Default::default() };
        panel.set_style(WeaponStyle::Hotbar);
        assert_eq!(panel.hovered_index, None);
        let mut draw = |panel: &mut WeaponPanel, pointer| {
            panel.render_and_interact(&ov, &mut fonts, pointer, &layout, &theme, &weapons, true)
        };
        draw(&mut panel, PointerFrame { x: bar.x + bar.w - 24., y: bar.y + 60., ..Default::default() });
        assert_eq!(panel.hovered_index, Some(8));
        draw(&mut panel, PointerFrame {
            x: bar.x + 210., y: bar.y + 16., left_pressed: true, ..Default::default()
        });
        assert_eq!(panel.style(), WeaponStyle::RadialWheel);
        assert_eq!(panel.hovered_index, None);
        let center = PointerFrame { x: ov.width * 0.5, y: ov.height * 0.5, ..Default::default() };
        assert!(draw(&mut panel, center).is_none());
        for wheel in [0, 1] {
            panel.hovered_index = Some(8);
            draw(&mut panel, PointerFrame { wheel, ..center });
            assert_eq!(panel.hovered_index, None);
        }
    }

    #[test]
    fn wheel_legend_clears_the_default_prompt_band_at_720p() {
        let ov = crate::svg_atlas::tests::test_overlay();
        assert_eq!((ov.width, ov.height), (1280., 720.));
        let g = WheelLayout::new(&ov);
        assert!(g.footer.y + g.footer.h < 660.);
        assert!(g.cy + g.outer + 8. * g.s < g.footer.y - 7. * g.s);
    }

    #[test]
    fn quick_select_publishes_only_visible_artwork_and_clears_on_tab_or_close() {
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut panel = WeaponPanel::default();
        let theme = crate::theme::ThemePack::editorial().resolve();
        let mut qs = QuickSelectSnapshot { open: true, ..Default::default() };
        for (i, slot) in qs.slots.iter_mut().enumerate() {
            slot.occupied = true;
            slot.icon_node_ptr = 0x20000 + i * 0x100;
            slot.icon_kind = "pistol".into();
        }
        qs.medicine[0].present = true;
        qs.medicine[0].icon_node_ptr = 0x40000;
        qs.medicine[1].icon_node_ptr = 0x50000;
        let mut render = |qs: &QuickSelectSnapshot, p, color| {
            panel.render_from_quick_select(
                &surface,
                &mut fonts,
                p,
                false,
                &theme,
                qs,
                &PromptsBarSnapshot::default(),
                77,
                color,
                false,
            )
        };
        for color in [true] {
            let frame = render(&qs, PointerFrame::default(), color);
            assert_eq!(frame.anchors.len(), 9);
            for (i, a) in frame.anchors.iter().enumerate() {
                assert_eq!(a.kind, NativeArtwork::WheelIcon);
                assert_eq!(a.generation, 77);
                assert_eq!(a.alpha, 1., "native artwork must remain visible in color mode");
                assert!(!a.keep_native_transform && crate::vehicle_menu::valid_rect(a.dest));
                assert!(a.dest.x >= 0. && a.dest.y >= 0. && a.dest.x+a.dest.w <= 1. && a.dest.y+a.dest.h <= 1.);
                if i < 8 {
                    assert_eq!(a.node_ptr, qs.slots[i].icon_node_ptr);
                    let x = (a.dest.x + a.dest.w*0.5 - 0.5)*surface.width;
                    let y = (a.dest.y + a.dest.h*0.5 - 0.5)*surface.height;
                    assert_eq!(angle_to_sector(x, y, 8), i);
                } else { assert_eq!(a.node_ptr, qs.medicine[0].icon_node_ptr); }
            }
        }
        let mono = render(&qs, PointerFrame::default(), false);
        assert!(mono.anchors.is_empty(), "monochrome mode renders GPU-overlay silhouettes");
        let tab = render(&qs, PointerFrame { x: 700., y: 70., left_pressed: true, ..Default::default() }, true);
        assert!(tab.anchors.is_empty());
        assert_eq!(tab.action, Some(QuickSelectAction::ToggleTab));
        qs.open = false;
        assert!(render(&qs, PointerFrame::default(), true).anchors.is_empty());
    }

    #[test]
    fn wheel_artwork_mode_and_geometry_follow_the_live_slot() {
        let mut surface = crate::svg_atlas::tests::test_overlay();
        for (w, h) in [(1280.,720.), (1920.,1080.), (2560.,1440.), (3440.,1440.)] {
            surface.width = w;
            surface.height = h;
            let g = WheelLayout::new(&surface);
            assert!(g.cy + g.outer + 8.*g.s < g.footer.y);
            for i in 0..8 {
                let r = g.icon(i);
                for x in [r.x, r.x+r.w] {
                    for y in [r.y, r.y+r.h] {
                        let d = (x-g.cx).hypot(y-g.cy);
                        assert!(d > g.inner && d < g.outer);
                        assert_eq!(angle_to_sector(x-g.cx,y-g.cy,8), i);
                    }
                }
            }
            let mut frame = WheelFrame::default();
            let r = g.icon(0);
            assert!(matches!(frame.artwork(&surface,r,3,0x20000,"pistol",true),Some(Artwork::Native)));
            assert!(matches!(frame.artwork(&surface,r,3,0x21000,"pistol",false),Some(Artwork::Silhouette(..))));
            assert!(matches!(frame.artwork(&surface,r,3,0x21000,"unknown",false),Some(Artwork::Native)));
            assert_eq!(frame.anchors[1].node_ptr, 0x21000);
            assert_eq!(frame.anchors[1].alpha, 1.);
            assert!(frame.artwork(&surface,r,3,0x21000,"unknown",false).is_none());
            assert!(matches!(frame.artwork(&surface,r,3,0,"pistol",false),Some(Artwork::Silhouette(..))));
            assert!(frame.artwork(&surface,r,3,0,"pistol",true).is_none());
            assert!(frame.artwork(&surface,r,3,0,"unknown",false).is_none());
            assert_eq!(frame.anchors.len(), 2);
        }
    }

    #[test]
    fn cold_wheel_reads_current_hash_without_promoting_equipment_to_selection() {
        let mut inventory = WeaponSnapshot {
            ready: true,
            current_hash: 91,
            weapons: vec![
                mk_weapon(91, "Sans arme", WheelCategory::Unarmed, true, false, false),
                mk_weapon(92, "Sidearm", WheelCategory::Sidearm, false, false, false),
            ],
            ..Default::default()
        };
        let mut qs = QuickSelectSnapshot { open: true, ..Default::default() };
        for i in [0, 2] {
            qs.slots[i] = QuickSelectSlot {
                occupied: true,
                node_ptr: 0x30000 + 64 * i,
                icon_texture: 11 + i as u64,
                cycle_index: 1,
                cycle_total: 1,
                ..Default::default()
            };
        }
        qs.slots[0].sublabel = "30 / 67".into();
        let refresh = |qs: &mut QuickSelectSnapshot, inventory: &WeaponSnapshot| {
            crate::enrich_quick_select_slots(qs, &QuickSelectSnapshot::default(), inventory);
        };
        refresh(&mut qs, &inventory);
        assert!(qs.selection().is_none());
        assert_eq!(neutral_hub(&qs), ("Sans arme", "", "In Hand"));
        assert!(qs.slots[2].equipped && !qs.slots[0].equipped);
        qs.selected_slot = Some(0);
        qs.slots[0].item_name = "Sidearm".into();
        refresh(&mut qs, &inventory);
        assert_eq!(WheelSelection::resolve(&qs, false).unwrap().hub(), ("Sidearm", "30 / 67", ""));
        assert!(qs.slots[2].equipped && !qs.slots[0].equipped);

        qs.selected_slot = None;
        qs.slots[0].item_name.clear();
        inventory.current_hash = 92;
        refresh(&mut qs, &inventory);
        assert_eq!(neutral_hub(&qs), ("Sidearm", "30 / 67", "In Hand"));
        assert!(qs.slots[0].equipped && !qs.slots[2].equipped);
        qs.slots[0].cycle_total = 2;
        refresh(&mut qs, &inventory);
        assert_eq!(neutral_hub(&qs), ("Sidearm", "", "In Hand"));
        assert!(qs.slots.iter().all(|slot| !slot.equipped));
        qs.slots[0].cycle_total = 1;
        qs.slots[1] = qs.slots[0].clone();
        qs.slots[1].node_ptr += 64;
        refresh(&mut qs, &inventory);
        assert!(qs.slots.iter().all(|slot| !slot.equipped));
        inventory.weapons[1].in_trunk = true;
        refresh(&mut qs, &inventory);
        assert_eq!(neutral_hub(&qs), ("Weapons", "", ""));
        qs.tab = QuickSelectTab::Items;
        refresh(&mut qs, &inventory);
        assert_eq!(neutral_hub(&qs), ("Items", "", ""));
    }

    #[test]
    fn native_medicine_anchor_compensates_x_without_shifting_hit_bounds() {
        let ov = crate::svg_atlas::tests::test_overlay();
        let g = WheelLayout::new(&ov);
        let mut fonts = CustomFontCache::default();
        let theme = crate::theme::ThemePack::editorial().resolve();
        let mut panel = WeaponPanel::default();
        let mut qs = QuickSelectSnapshot {
            open: true,
            tab: QuickSelectTab::Items,
            ..Default::default()
        };
        qs.medicine[0] = crate::fwui_hooks::QuickSelectMedicine {
            present: true,
            qty_text: "4".into(),
            icon_node_ptr: 0x30000,
        };
        qs.medicine[1] = crate::fwui_hooks::QuickSelectMedicine {
            present: true,
            qty_text: "3".into(),
            icon_node_ptr: 0x30100,
        };
        let frame = panel.render_from_quick_select(
            &ov,
            &mut fonts,
            PointerFrame::default(),
            false,
            &theme,
            &qs,
            &PromptsBarSnapshot::default(),
            1,
            true,
            false,
        );
        let h_group = MedicineLayout::new(g.footer, g.footer.x, g.s, ov.measure("Health  4", body_scale(&ov, MEDICINE_PX * g.s)).0);
        let b_group = MedicineLayout::new(g.footer, g.footer.x + h_group.bounds.w + MEDICINE_GAP * g.s, g.s, ov.measure("Boost  3", body_scale(&ov, MEDICINE_PX * g.s)).0);
        let h_anchor = frame.anchors.iter().find(|a| a.node_ptr == 0x30000).unwrap();
        let b_anchor = frame.anchors.iter().find(|a| a.node_ptr == 0x30100).unwrap();
        assert!((h_anchor.dest.x - (h_group.icon.x - NATIVE_MEDICINE_X_COMP_HEALTH * g.s) / ov.width).abs() < 1e-5);
        assert!((h_anchor.dest.y - h_group.icon.y / ov.height).abs() < 1e-5);
        assert!((b_anchor.dest.x - (b_group.icon.x - NATIVE_MEDICINE_X_COMP_BOOST * g.s) / ov.width).abs() < 1e-5);
        assert!((b_anchor.dest.y - b_group.icon.y / ov.height).abs() < 1e-5);
    }

    #[test]
    fn monochrome_wheel_uses_overlay_silhouettes_and_cold_sector_fallbacks() {
        let ov = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let theme = crate::theme::ThemePack::editorial().resolve();
        let mut panel = WeaponPanel::default();
        let mut qs = QuickSelectSnapshot {
            open: true,
            tab: QuickSelectTab::Weapons,
            ..Default::default()
        };
        qs.slots[0] = QuickSelectSlot {
            node_ptr: 0x30000,
            icon_node_ptr: 0x30100,
            icon_texture: 77,
            occupied: true,
            icon_kind: "pistol".into(),
            ..Default::default()
        };
        qs.slots[3] = QuickSelectSlot {
            node_ptr: 0x30200,
            icon_node_ptr: 0x30300,
            icon_texture: 78,
            occupied: true,
            ..Default::default()
        };
        qs.medicine[0] = crate::fwui_hooks::QuickSelectMedicine {
            present: true,
            qty_text: "4".into(),
            icon_node_ptr: 0x30400,
        };
        let mono = panel.render_from_quick_select(
            &ov,
            &mut fonts,
            PointerFrame::default(),
            false,
            &theme,
            &qs,
            &PromptsBarSnapshot::default(),
            5,
            false,
            false,
        );
        assert!(mono.anchors.is_empty());
        assert_eq!(sector_silhouette(QuickSelectTab::Weapons, 3), "equipment");
        assert_eq!(sector_silhouette(QuickSelectTab::Items, 5), "armor");

        let color = panel.render_from_quick_select(
            &ov,
            &mut fonts,
            PointerFrame::default(),
            false,
            &theme,
            &qs,
            &PromptsBarSnapshot::default(),
            5,
            true,
            false,
        );
        assert_eq!(color.anchors.len(), 3);
        assert!(color.anchors.iter().all(|a| a.kind == NativeArtwork::WheelIcon));
    }

    #[test]
    fn medicine_groups_fit_complete_icons_and_measured_labels() {
        let mut ov = crate::svg_atlas::tests::test_overlay();
        for (w, h) in [(1280., 720.), (1920., 1080.), (2560., 1440.), (3440., 1440.)] {
            ov.width = w;
            ov.height = h;
            let g = WheelLayout::new(&ov);
            let mut x = g.footer.x;
            for width in [78., 71.] {
                let group = MedicineLayout::new(g.footer, x, g.s, width * g.s);
                let icon = group.icon;
                assert_eq!(icon.x - group.key.x - group.key.w, 8. * g.s);
                assert_eq!(group.label.x - icon.x - icon.w, 8. * g.s);
                assert_eq!(icon.w, icon.h);
                assert!(icon.y >= g.footer.y && icon.y + icon.h <= g.footer.y + g.footer.h);
                assert_eq!(group.label.w, (width * g.s).ceil());
                assert_eq!(group.bounds.x + group.bounds.w, group.label.x + group.label.w);
                assert!(group.bounds.x + group.bounds.w <= g.footer.x + g.footer.w * 0.41);
                x += group.bounds.w + MEDICINE_GAP * g.s;
            }
        }
    }

    #[test]
    fn counter_padding_tracks_tabular_digits_and_keeps_the_same_center() {
        let ov = crate::svg_atlas::tests::test_overlay();
        let g = WheelLayout::new(&ov);
        for i in 0..8 {
            let single = g.counter(i, 10.);
            let ammo = g.counter(i, 58.);
            assert_eq!((single.w, ammo.w), (24., 72.));
            assert_eq!(single.x + single.w * 0.5, ammo.x + ammo.w * 0.5);
            assert!(g.icon(i).h > 68. && g.icon(i).w > 111.);
        }
    }

    #[test]
    fn selected_sector_hub_and_equipped_pip_are_independent() {
        let mut qs = QuickSelectSnapshot {
            open: true,
            selected_slot: Some(7),
            center_title: "Unarmed".into(),
            center_subtitle: "In Hand".into(),
            ..Default::default()
        };
        for (i, title) in [(2, "Unarmed"), (7, "Explosives")] {
            qs.slots[i] = QuickSelectSlot {
                node_ptr: 0x30000 + i * 64,
                icon_node_ptr: 0x50000 + i * 64,
                icon_texture: 123 + i as u64,
                occupied: true,
                item_name: title.into(),
                ..Default::default()
            };
        }
        qs.slots[2].subtitle = "In Hand".into();
        qs.slots[7].sublabel = "3".into();
        qs.slots[7].has_badge = true;
        let mut inventory = WeaponSnapshot {
            ready: true,
            current_hash: 91,
            ..Default::default()
        };
        inventory.weapons.push(mk_weapon(
            91,
            "Unarmed",
            WheelCategory::Unarmed,
            true,
            false,
            false,
        ));
        inventory.weapons.push(mk_weapon(
            25,
            "Explosives",
            WheelCategory::Throwable,
            false,
            false,
            false,
        ));
        crate::enrich_quick_select_slots(&mut qs, &QuickSelectSnapshot::default(), &inventory);
        assert!(qs.slots[2].equipped && !qs.slots[7].equipped);
        let selected = WheelSelection::resolve(&qs, false).unwrap();
        assert_eq!(selected.target.index, 7);
        assert_eq!(selected.hub(), ("Explosives", "3", ""));
        assert_eq!(
            WheelSelection::resolve(&qs, true).unwrap().hub(),
            ("Explosives", "3", "Trunk")
        );
        qs.selected_slot = Some(2);
        let selected = WheelSelection::resolve(&qs, false).unwrap();
        assert_eq!(selected.target.index, 2);
        assert_eq!(selected.hub(), ("Unarmed", "", "In Hand"));
        qs.selected_slot = None;
        assert!(WheelSelection::resolve(&qs, false).is_none());
        let ov = crate::svg_atlas::tests::test_overlay();
        let g = WheelLayout::new(&ov);
        let (px, py) = g.pip(2);
        assert_eq!(angle_to_sector(px - g.cx, py - g.cy, 8), 2);
        assert!(((px - g.cx).hypot(py - g.cy) - g.inner - 5. * g.s).abs() < 0.01);
        let mut next = qs.clone();
        next.slots[2].item_name.clear();
        next.slots[2].equipped = false;
        crate::enrich_quick_select_slots(&mut next, &qs, &inventory);
        assert!(next.slots[2].equipped);
        next.slots[2].icon_texture += 1;
        next.slots[2].item_name.clear();
        next.slots[2].equipped = false;
        crate::enrich_quick_select_slots(&mut next, &qs, &inventory);
        assert!(!next.slots[2].equipped && next.slots[2].item_name.is_empty());
    }

    #[test]
    fn real_wheel_draws_only_the_equipped_pip_and_rejects_stale_center_text() {
        thread_local! {
            static PIPS: std::cell::RefCell<Vec<(f32, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        extern "C" fn circle(_: usize, x: f32, y: f32, _: f32, r: f32, g: f32, b: f32, a: f32, stroke: f32) {
            if [r, g, b, a] == BONE.to_array() && stroke == 0. {
                PIPS.with_borrow_mut(|points| points.push((x, y)));
            }
        }
        let mut ov = crate::svg_atlas::tests::test_overlay();
        ov.circle = circle;
        let mut panel = WeaponPanel::default();
        let mut fonts = CustomFontCache::default();
        let theme = crate::theme::ThemePack::editorial().resolve();
        let mut qs = QuickSelectSnapshot {
            open: true,
            selected_slot: Some(7),
            center_title: "Unarmed".into(),
            center_subtitle: "In Hand".into(),
            ..Default::default()
        };
        qs.slots[2] = QuickSelectSlot {
            node_ptr: 0x30000,
            icon_node_ptr: 0x40000,
            icon_texture: 11,
            occupied: true,
            equipped: true,
            item_name: "Unarmed".into(),
            ..Default::default()
        };
        qs.slots[7] = QuickSelectSlot {
            node_ptr: 0x31000,
            icon_node_ptr: 0x41000,
            icon_texture: 12,
            occupied: true,
            item_name: "Explosives".into(),
            count_text: "3".into(),
            ..Default::default()
        };
        panel.render_from_quick_select(
            &ov,
            &mut fonts,
            PointerFrame::default(),
            false,
            &theme,
            &qs,
            &PromptsBarSnapshot::default(),
            1,
            true,
            false,
        );
        assert_eq!(PIPS.take(), [WheelLayout::new(&ov).pip(2)]);
        assert!(fonts.has_display_label("Explosives", 31.));
        assert!(!fonts.has_display_label("Unarmed", 31.));
        let mut neutral = qs.clone();
        neutral.selected_slot = None;
        neutral.in_hand = "Unarmed".into();
        let frame = panel.render_from_quick_select(
            &ov, &mut fonts, PointerFrame::default(), false, &theme, &neutral,
            &PromptsBarSnapshot::default(), 1, true, false,
        );
        assert_eq!(PIPS.take(), [WheelLayout::new(&ov).pip(2)]);
        assert!(fonts.has_display_label("Unarmed", 31.));
        assert!(frame.action.is_none());
        let mut stale = qs.clone();
        stale.slots[7].item_name.clone_from(&qs.center_title);
        stale.slots[7].subtitle.clone_from(&qs.center_subtitle);
        crate::enrich_quick_select_slots(&mut stale, &qs, &WeaponSnapshot::default());
        assert!(stale.selection().is_none() && stale.center_title.is_empty());
    }

    #[test]
    fn medicine_hints_cannot_dispatch_boost_or_click_a_different_item() {
        unsafe extern "C" fn measure(
            _: usize, text: pengvin_mod::Utf8, _: f32, width: *mut f32, _: *mut f32,
        ) {
            // SAFETY: Overlay::measure supplies a writable width for this call.
            unsafe { *width = text.len as f32 * 8. };
        }
        let mut ov = crate::svg_atlas::tests::test_overlay();
        ov.measure = measure;
        let g = WheelLayout::new(&ov);
        let mut fonts = CustomFontCache::default();
        let theme = crate::theme::ThemePack::editorial().resolve();
        let mut panel = WeaponPanel::default();
        let mut qs = QuickSelectSnapshot {
            open: true,
            tab: QuickSelectTab::Items,
            ..Default::default()
        };
        for med in &mut qs.medicine {
            med.present = true;
            med.qty_text = "4".into();
        }
        let mut click = |qs: &QuickSelectSnapshot, x, y| {
            let p = PointerFrame {
                x,
                y,
                left_pressed: true,
                ..Default::default()
            };
            panel
                .render_from_quick_select(
                    &ov,
                    &mut fonts,
                    p,
                    false,
                    &theme,
                    qs,
                    &PromptsBarSnapshot::default(),
                    9,
                    true,
                    false,
                )
                .action
        };
        let mut x = g.footer.x;
        for (i, text) in ["Health  4", "Boost  4"].iter().enumerate() {
            let group = MedicineLayout::new(g.footer, x, g.s, ov.measure(text, 1.).0);
            x += group.bounds.w + MEDICINE_GAP * g.s;
            let label = group.label;
            assert_eq!(group.label.x - group.icon.x - group.icon.w, 8. * g.s);
            assert_eq!(
                click(&qs, label.x + 5., label.y + 5.),
                if i == 0 {
                    Some(QuickSelectAction::UseHealth)
                } else {
                    None
                }
            );
        }
        assert_eq!(click(&qs, g.footer.x + 160., g.footer.y + 12.), None);
        qs.slots[7] = QuickSelectSlot {
            node_ptr: 0x30000,
            occupied: true,
            can_accept: true,
            ..Default::default()
        };
        let (x, y) = g.art_center(7);
        // Clicking an occupied Items wedge dispatches ActivateItem even before native focus catches up.
        assert_eq!(
            click(&qs, x, y),
            Some(QuickSelectAction::ActivateItem(qs.target(7).unwrap()))
        );
        // An unfocused card's gate is unknown until native focus catches up.
        qs.slots[7].can_accept = false;
        assert_eq!(
            click(&qs, x, y),
            Some(QuickSelectAction::ActivateItem(qs.target(7).unwrap()))
        );
        qs.slots[7].can_accept = true;
        // Clicking an empty Items wedge dispatches nothing.
        let (ex, ey) = g.art_center(1);
        assert_eq!(click(&qs, ex, ey), None);
        qs.selected_slot = Some(7);
        assert_eq!(click(&qs, g.cx, g.cy - 170.), None);
        assert_eq!(
            click(&qs, x, y),
            Some(QuickSelectAction::ActivateItem(qs.selection().unwrap()))
        );
        qs.slots[7].can_accept = false;
        assert_eq!(click(&qs, x, y), None);

        qs.tab = QuickSelectTab::Weapons;
        assert_eq!(click(&qs, x, y), None);
        qs.slots[7].can_accept = true;
        assert_eq!(click(&qs, x, y), Some(QuickSelectAction::ActivateItem(qs.selection().unwrap())));
        qs.selected_slot = Some(1);
        assert_eq!(click(&qs, x, y), None);
    }

    #[test]
    fn wheel_hover_syncs_focus_only_on_pointer_motion() {
        let ov = crate::svg_atlas::tests::test_overlay();
        let g = WheelLayout::new(&ov);
        let mut fonts = CustomFontCache::default();
        let theme = crate::theme::ThemePack::editorial().resolve();
        let mut panel = WeaponPanel::default();
        let mut qs = QuickSelectSnapshot {
            open: true,
            tab: QuickSelectTab::Weapons,
            selected_slot: Some(0),
            ..Default::default()
        };
        qs.slots[0] = QuickSelectSlot {
            node_ptr: 0x30000,
            occupied: true,
            ..Default::default()
        };
        qs.slots[2] = QuickSelectSlot {
            node_ptr: 0x32000,
            occupied: true,
            ..Default::default()
        };
        let (x0, y0) = g.art_center(2);
        // First stationary frame establishes baseline without overriding native selection.
        let f0 = panel.render_from_quick_select(
            &ov,
            &mut fonts,
            PointerFrame { x: x0, y: y0, ..Default::default() },
            false,
            &theme,
            &qs,
            &PromptsBarSnapshot::default(),
            1,
            false,
            false,
        );
        assert_eq!(f0.focus_slot, None);
        // Moving into sector 2 emits a focus sync request.
        let f1 = panel.render_from_quick_select(
            &ov,
            &mut fonts,
            PointerFrame { x: x0 + 6.0, y: y0 + 2.0, ..Default::default() },
            false,
            &theme,
            &qs,
            &PromptsBarSnapshot::default(),
            1,
            false,
            false,
        );
        assert_eq!(f1.focus_slot, Some(2));
        assert!(f1.cancel_activation);
        // Stationary at sector 2 does not re-emit focus.
        let f2 = panel.render_from_quick_select(
            &ov,
            &mut fonts,
            PointerFrame { x: x0 + 6.0, y: y0 + 2.0, ..Default::default() },
            false,
            &theme,
            &qs,
            &PromptsBarSnapshot::default(),
            1,
            false,
            false,
        );
        assert_eq!(f2.focus_slot, None);
        assert!(!f2.cancel_activation);
    }

    #[test]
    fn wheel_hints_require_selected_count_and_bound_live_action() {
        let mut qs = QuickSelectSnapshot {
            open: true,
            selected_slot: Some(0),
            ..Default::default()
        };
        qs.slots[0] = QuickSelectSlot {
            occupied: true,
            node_ptr: 0x20000,
            cycle_total: 1,
            ..Default::default()
        };
        qs.slots[1].cycle_total = 4;
        let mut prompts = PromptsBarSnapshot::default();
        let empty = [("", "", ""); 2];
        assert_eq!(
            WheelSelection::resolve(&qs, false).unwrap().hints(&qs, &prompts),
            empty
        );
        qs.prompts.push("Drop".into());
        prompts.entries.push(crate::fwui_hooks::PromptBarEntry {
            label: "Drop".into(),
            keys: vec!["F".into()],
            action_hashes: vec![1],
            ..Default::default()
        });
        assert_eq!(
            WheelSelection::resolve(&qs, false).unwrap().hints(&qs, &prompts),
            empty
        );
        qs.slots[0].cycle_total = 3;
        prompts.entries[0].keys = vec!["E".into()];
        assert_eq!(
            WheelSelection::resolve(&qs, false).unwrap().hints(&qs, &prompts),
            [("E", "", "Drop"), ("Scroll", "", "Cycle")]
        );
        prompts.entries[0].action_hashes.clear();
        assert_eq!(
            WheelSelection::resolve(&qs, false).unwrap().hints(&qs, &prompts)[0],
            empty[0]
        );
    }

    #[test]
    fn smoke_is_uniform_rim_is_connected_and_counters_are_protected() {
        use crate::ui_kit::tests::luminance;
        let under = luminance(MATTE) * COUNTER_UNDERPRINT + 1. - COUNTER_UNDERPRINT;
        let white_scene = luminance(MATTE) * MATTE.a + under * (1. - MATTE.a);
        assert!((luminance(BONE) + 0.05) / (white_scene + 0.05) > 10.);
        let mut ov = crate::svg_atlas::tests::test_overlay();
        for (w, h) in [(1280., 720.), (1920., 1080.), (2560., 1440.), (3440., 1440.)] {
            ov.width = w;
            ov.height = h;
            let g = WheelLayout::new(&ov);
            for i in 0..8 {
                let (smoke, _) = g.arc_mesh(sector_angle(i), g.inner, MATTE.with_alpha(SMOKE_ALPHA), false);
                assert!(smoke.iter().all(|v| v.a == SMOKE_ALPHA));
                let (rim, indices) = g.arc_mesh(sector_angle(i), g.outer - 4. * g.s, BONE, true);
                let tip = rim.len() / 2; // outer vertex of the center pair
                let distance = |j: usize| (rim[j].x - g.cx).hypot(rim[j].y - g.cy);
                assert!((distance(tip) - g.outer - 7. * g.s).abs() < 0.01);
                for neighbor in [tip - 2, tip + 2] {
                    assert!(
                        indices
                            .chunks_exact(3)
                            .any(|tri| tri.contains(&(tip as u32)) && tri.contains(&(neighbor as u32)))
                    );
                }
                let icon = g.icon(i);
                assert!((1.35..=1.55).contains(&(icon.w / (82. * g.s))));
                assert!((1.35..=1.55).contains(&(icon.h / (50. * g.s))));
                let band = g.counter(i, 100. * g.s);
                assert!(band.y + band.h < icon.y || icon.y + icon.h < band.y);
                for x in [band.x, band.x + band.w] {
                    for y in [band.y, band.y + band.h] {
                        assert_eq!(angle_to_sector(x - g.cx, y - g.cy, 8), i);
                        assert!((x - g.cx).hypot(y - g.cy) < g.outer);
                    }
                }
            }
        }
    }

    #[test]
    fn absent_artwork_uses_display_labels_and_cycle_metadata_is_not_ammo() {
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        let mut panel = WeaponPanel::default();
        let theme = crate::theme::ThemePack::editorial().resolve();
        let mut qs = QuickSelectSnapshot { open: true, tab: QuickSelectTab::Items, ..Default::default() };
        let slot = &mut qs.slots[0];
        slot.occupied = true;
        slot.item_name = "Equipment".into();
        slot.node_ptr = 0x20000;
        slot.can_accept = true;
        qs.selected_slot = Some(0);
        slot.sublabel = "(1 / 3)".into();
        slot.cycle_total = 3;
        assert_eq!(slot_count(slot), "");
        slot.sublabel = "12 / 36  (1 / 3)".into();
        assert_eq!(slot_count(slot), "12 / 36");
        let p = PointerFrame {
            x: 640.,
            y: 160.,
            left_pressed: true,
            ..Default::default()
        };
        let frame = panel.render_from_quick_select(
            &surface,
            &mut fonts,
            p,
            false,
            &theme,
            &qs,
            &PromptsBarSnapshot::default(),
            1,
            true,
            true,
        );
        assert!(frame.anchors.is_empty());
        assert!(fonts.has_display_label("Equipment", 23.));
        assert_eq!(
            frame.action,
            Some(QuickSelectAction::ActivateItem(qs.selection().unwrap()))
        );
    }

    fn mk_weapon(
        hash: u32,
        name: &str,
        cat: WheelCategory,
        is_unarmed: bool,
        is_tool: bool,
        in_trunk: bool,
    ) -> WeaponEntry {
        WeaponEntry {
            hash,
            name: name.into(),
            ammo: if is_unarmed || is_tool { -1 } else { 24 },
            clip_size: if is_unarmed || is_tool { 0 } else { 15 },
            is_unarmed,
            is_tool,
            category: cat,
            guid: in_trunk.then_some([hash as u64, 1]),
            slot_id: 0,
            in_trunk,
            from_veh_trunk: false,
        }
    }

    fn mk_item(hash: u32, name: &str, cat: WheelCategory, qty: i64, eq: bool) -> InventoryItemEntry {
        InventoryItemEntry {
            guid: [hash as u64, 2],
            item_hash: hash,
            slot_id: 0,
            category: cat,
            name: name.into(),
            quantity: qty,
            is_equipped: eq,
            is_stackable: cat == WheelCategory::Consumable,
            in_wardrobe: false,
            available_on_foot: cat != WheelCategory::Outfit,
            child_items: Vec::new(),
        }
    }

    #[test]
    fn short_press_tab_holsters_and_redraws_last_weapon() {
        let mut panel = WeaponPanel::default();
        let mut snap = WeaponSnapshot {
            ready: true,
            current_hash: 2,
            weapons: vec![
                mk_weapon(1, "Unarmed", WheelCategory::Unarmed, true, false, false),
                mk_weapon(2, "Girardi ES9", WheelCategory::Sidearm, false, false, false),
                mk_weapon(3, "Fishing Rod", WheelCategory::Tool, false, true, false),
            ],
            ..Default::default()
        };
        // Short tap while armed -> holsters to Unarmed and remembers hash 2.
        panel.open_hold_for(&snap);
        assert_eq!(panel.release_hold(&snap), Some(WeaponCommand::Equip(1)));
        assert_eq!(panel.last_equipped_weapon, Some(2));
        // Short tap while unarmed -> re-draws hash 2.
        snap.current_hash = 1;
        panel.open_hold_for(&snap);
        assert_eq!(panel.release_hold(&snap), Some(WeaponCommand::Equip(2)));
        // Long hold hovering sector 0 (SIDEARM) -> equips Girardi ES9.
        panel.open_hold_for(&snap);
        panel.tab_down_at = Some(Instant::now() - Duration::from_millis(250));
        panel.hovered_index = Some(0);
        assert_eq!(panel.release_hold(&snap), Some(WeaponCommand::Equip(2)));
    }

    #[test]
    fn weapon_cycle_wraps_cleanly() {
        let panel = WeaponPanel {
            open: true,
            ..Default::default()
        };
        let snap = WeaponSnapshot {
            ready: true,
            current_hash: 1,
            weapons: vec![
                mk_weapon(1, "Unarmed", WheelCategory::Unarmed, true, false, false),
                mk_weapon(2, "Pistol", WheelCategory::Sidearm, false, false, false),
                mk_weapon(3, "Fishing Rod", WheelCategory::Tool, false, true, false),
            ],
            ..Default::default()
        };
        assert_eq!(panel.cycle(&snap, 1), Some(WeaponCommand::Equip(2)));
        assert_eq!(panel.cycle(&snap, -1), Some(WeaponCommand::Equip(3)));
        assert_eq!(panel.select_slot(&snap, 2), Some(WeaponCommand::Equip(3)));
    }

    #[test]
    fn eight_slot_weapons_and_items_builders_map_categories_and_trunk() {
        let mut panel = WeaponPanel::default();
        let snap = WeaponSnapshot {
            ready: true,
            current_hash: 2,
            weapons: vec![
                mk_weapon(1, "Unarmed", WheelCategory::Unarmed, true, false, false),
                mk_weapon(2, "Girardi ES9", WheelCategory::Sidearm, false, false, false),
                mk_weapon(3, "Fishing Rod", WheelCategory::Tool, false, true, false),
            ],
            stashed_weapons: vec![
                mk_weapon(10, "Longshot", WheelCategory::Longarm, false, false, true),
                mk_weapon(11, "Klose K17", WheelCategory::Smg, false, false, true),
            ],
            near_trunk: true,
            trunk_available: true,
            inventory_items: vec![
                mk_item(20, "Ski Mask", WheelCategory::Mask, 1, false),
                mk_item(21, "Didier Sachs Cap", WheelCategory::Hat, 1, true),
                mk_item(22, "Body Armor", WheelCategory::BodyArmor, 1, true),
                mk_item(23, "Meteorite Bar", WheelCategory::Consumable, 5, false),
            ],
            ..Default::default()
        };

        let w_slots = build_weapons_slots(&snap);
        assert_eq!(w_slots[0].title, "SIDEARM");
        assert_eq!(w_slots[0].items.len(), 1);
        assert_eq!(w_slots[2].title, "UNARMED");
        assert_eq!(w_slots[2].items.len(), 1);
        assert_eq!(w_slots[3].title, "EQUIPMENT");
        assert_eq!(w_slots[3].items.len(), 1);
        assert_eq!(w_slots[5].title, "MELEE");
        assert_eq!(w_slots[5].items.len(), 0);
        assert_eq!(w_slots[6].title, "LONGARM");
        assert_eq!(w_slots[6].items.len(), 3); // Empty (+) at 0, then stashed Klose K17 + Longshot
        assert_eq!(w_slots[6].items[0].name(), "+");
        assert!(w_slots[6].items[0].command().is_none());
        assert_eq!(w_slots[6].items[1].name(), "Klose K17");
        assert_eq!(w_slots[6].items[2].name(), "Longshot");

        panel.scroll_slot(6, w_slots[6].items.len(), 1);
        assert_eq!(panel.weapons_slot_idx[6], 1);
        panel.scroll_slot(6, w_slots[6].items.len(), 1);
        assert_eq!(panel.weapons_slot_idx[6], 2);
        panel.scroll_slot(6, w_slots[6].items.len(), 1);
        assert_eq!(panel.weapons_slot_idx[6], 0);

        panel.flip_tab();
        assert_eq!(panel.tab, WheelTab::Items);
        let i_slots = build_items_slots(&snap);
        assert_eq!(i_slots[0].title, "MASK");
        assert_eq!(i_slots[0].items.len(), 1);
        assert_eq!(i_slots[2].title, "HAT");
        assert_eq!(i_slots[2].items.len(), 1);
        assert_eq!(i_slots[5].title, "BODY ARMOR");
        assert_eq!(i_slots[5].items.len(), 1);
        assert_eq!(i_slots[7].title, "SMOKES & DRUGS");
        assert_eq!(i_slots[7].items.len(), 1);
    }

    #[test]
    fn angle_to_sector_maps_cardinal_directions_cleanly() {
        assert_eq!(angle_to_sector(0.0, -100.0, 4), 0); // 12 o'clock (top)
        assert_eq!(angle_to_sector(100.0, 0.0, 4), 1);  // 3 o'clock (right)
        assert_eq!(angle_to_sector(0.0, 100.0, 4), 2);  // 6 o'clock (bottom)
        assert_eq!(angle_to_sector(-100.0, 0.0, 4), 3); // 9 o'clock (left)
    }

    #[test]
    fn radial_hover_sector_has_no_outer_dead_zone() {
        // Far top-right corner of the screen still activates sector 1 (HEAVY / TOOLS).
        assert_eq!(radial_hover_sector(600.0, -400.0, 80.0, false), Some(1));
        // Inside center hub dead-zone.
        assert_eq!(radial_hover_sector(10.0, 10.0, 80.0, false), None);
        // Blocked when hovering top tabs or bottom action bar.
        assert_eq!(radial_hover_sector(600.0, -400.0, 80.0, true), None);
    }

    #[test]
    fn trunk_context_requires_proximity_or_prompt() {
        let mut snap = WeaponSnapshot {
            trunk_available: true,
            near_trunk: false,
            trunk_prompt_active: false,
            ..Default::default()
        };
        assert!(!is_trunk_context(&snap));
        snap.near_trunk = true;
        assert!(is_trunk_context(&snap));
        snap.near_trunk = false;
        snap.trunk_prompt_active = true;
        assert!(is_trunk_context(&snap));
    }

    #[test]
    fn items_slots_gate_outfits_and_wardrobe_items_to_trunk() {
        let mut wardrobe_hat = mk_item(30, "Wardrobe Hat", WheelCategory::Hat, 1, false);
        wardrobe_hat.in_wardrobe = true;
        wardrobe_hat.available_on_foot = false;

        let mut snap = WeaponSnapshot {
            ready: true,
            inventory_items: vec![
                mk_item(20, "Ski Mask", WheelCategory::Mask, 1, true),
                mk_item(21, "Worn Cap", WheelCategory::Hat, 1, true),
                wardrobe_hat,
                mk_item(22, "Street Outfit", WheelCategory::Outfit, 1, false),
                mk_item(23, "Body Armor", WheelCategory::BodyArmor, 1, true),
                mk_item(24, "Meteorite Bar", WheelCategory::Consumable, 5, false),
            ],
            ..Default::default()
        };

        // On foot: outfits hidden, wardrobe-only hat hidden, worn/on-person items visible.
        let foot_slots = build_items_slots(&snap);
        assert_eq!(foot_slots[0].items.len(), 1);
        assert_eq!(foot_slots[2].items.len(), 1);
        assert_eq!(foot_slots[3].items.len(), 0);
        assert_eq!(foot_slots[5].items.len(), 1);
        assert_eq!(foot_slots[7].items.len(), 1);

        // At trunk: outfits appear, while wardrobe-only hats stay out of the car trunk wheel.
        snap.near_trunk = true;
        let trunk_slots = build_items_slots(&snap);
        assert_eq!(trunk_slots[2].items.len(), 1);
        assert_eq!(trunk_slots[3].items.len(), 1);
    }

    #[test]
    fn items_slots_exclude_tools_and_zero_qty_consumables() {
        let snap = WeaponSnapshot {
            ready: true,
            inventory_items: vec![
                mk_item(10, "Slim Jim", WheelCategory::Tool, 1, false),
                mk_item(11, "Empty Snack", WheelCategory::Consumable, 0, false),
                mk_item(12, "Cigarettes", WheelCategory::Consumable, 40, false),
                mk_item(13, "Zombix", WheelCategory::Medicine, 5, false),
                mk_item(14, "Meteorite Bar", WheelCategory::Food, 1, false),
            ],
            ..Default::default()
        };
        let slots = build_items_slots(&snap);
        assert_eq!(slots[1].items.len(), 0);
        assert_eq!(slots[7].items.len(), 1);
        assert_eq!(slots[7].items[0].name(), "Cigarettes");

        let mut panel = WeaponPanel::default();
        panel.open_hold_for(&snap);
        panel.hovered_index = Some(7);
        assert!(panel.use_medicine_slot(&snap, 0).is_some());
        // After firing an action while Tab is held, releasing Tab must NOT fire a second command.
        assert!(panel.release_hold(&snap).is_none());
    }

    #[test]
    fn equip_from_stash_uses_explicit_from_veh_trunk_flag() {
        let mut ped_stash = mk_weapon(50, "Stashed Rifle", WheelCategory::Longarm, false, false, true);
        ped_stash.slot_id = 0x7a78c04d;
        ped_stash.from_veh_trunk = false;
        assert_eq!(
            WheelSlotEntry::Weapon(&ped_stash).command(),
            Some(WeaponCommand::EquipFromStash {
                guid: [50, 1],
                item_hash: 50,
                slot_id: 0x7a78c04d,
                from_veh_trunk: false,
            })
        );

        let mut veh_stash = ped_stash.clone();
        veh_stash.from_veh_trunk = true;
        assert_eq!(
            WheelSlotEntry::Weapon(&veh_stash).command(),
            Some(WeaponCommand::EquipFromStash {
                guid: [50, 1],
                item_hash: 50,
                slot_id: 0x7a78c04d,
                from_veh_trunk: true,
            })
        );
    }
}
