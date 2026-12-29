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

use crate::fwui_hooks::{QuickSelectSnapshot, QuickSelectTab};
use crate::input::PointerFrame;
use crate::layout::HudLayout;
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell_ex};
use crate::state::{
    InventoryItemEntry, WEAPON_UNARMED, WeaponCommand, WeaponEntry, WeaponSnapshot, WheelCategory,
};
use crate::theme::ResolvedTheme;

/// Delay before showing the radial wheel & slow-mo while `Tab` is held so short taps stay instant.
pub const TAB_VISUAL_DELAY: Duration = Duration::from_millis(90);
/// Release threshold under which `Tab` acts as a quick-draw / quick-holster toggle.
pub const TAB_SHORT_PRESS_MAX: Duration = Duration::from_millis(180);

const WHEEL_SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickSelectAction {
    ToggleTab,
    ActivateItem,
    UseHealth,
    UseBoost,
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

    let mut sidearm_count = 0usize;
    let mut longarm_count = 0usize;
    for w in &weapons.weapons {
        match w.category {
            WheelCategory::Sidearm => {
                if sidearm_count == 1 {
                    slots[1].items.push(WheelSlotEntry::Weapon(w));
                } else {
                    slots[0].items.push(WheelSlotEntry::Weapon(w));
                }
                sidearm_count += 1;
            }
            WheelCategory::Unarmed => slots[2].items.push(WheelSlotEntry::Weapon(w)),
            WheelCategory::Melee => slots[5].items.push(WheelSlotEntry::Weapon(w)),
            WheelCategory::Tool => slots[3].items.push(WheelSlotEntry::Weapon(w)),
            WheelCategory::Longarm | WheelCategory::Smg | WheelCategory::Heavy => {
                if longarm_count == 1 {
                    slots[4].items.push(WheelSlotEntry::Weapon(w));
                } else {
                    slots[6].items.push(WheelSlotEntry::Weapon(w));
                }
                longarm_count += 1;
            }
            WheelCategory::Throwable => slots[7].items.push(WheelSlotEntry::Weapon(w)),
            _ => slots[3].items.push(WheelSlotEntry::Weapon(w)),
        }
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
    pub style: WeaponStyle,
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
        }
    }
}

impl WeaponPanel {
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
        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);
        let cx = sw * 0.5;
        let cy = sh * 0.5;
        let inner_r = (sh * 0.115).clamp(66.0, 92.0);
        let outer_r = (sh * 0.305).clamp(178.0, 255.0);
        let card_r = outer_r + 22.0;

        let trunk_on = is_trunk_context(weapons);
        let mut command = None;

        // Subtle radial focus dim over gameplay.
        surface.rect(0.0, 0.0, sw, sh, [0.02, 0.03, 0.06, 0.34], 0.0);

        // Top 2-tab strip: [R]  WEAPONS | ITEMS (+ TRUNK ACCESS badge when active).
        let tab_y = (cy - outer_r - 50.0).max(18.0);
        let tab_w = 118.0_f32;
        let tab_gap = 8.0_f32;
        let total_tab_w = tab_w * 2.0 + tab_gap;
        let tab_x = cx - total_tab_w * 0.5;

        let r_badge = Rect::new(tab_x - 36.0, tab_y + 1.0, 26.0, 24.0);
        surface.rect(
            r_badge.x,
            r_badge.y,
            r_badge.w,
            r_badge.h,
            theme.surface_alt.with_alpha(0.92).to_array(),
            5.0,
        );
        surface.outline(
            r_badge.x,
            r_badge.y,
            r_badge.w,
            r_badge.h,
            theme.surface_border.to_array(),
            5.0,
            1.0,
        );
        surface.text(
            r_badge.x + r_badge.w * 0.5,
            r_badge.y + 5.0,
            "R",
            0.70,
            theme.text_primary.to_array(),
            1,
        );

        let w_tab_r = Rect::new(tab_x, tab_y, tab_w, 26.0);
        let i_tab_r = Rect::new(tab_x + tab_w + tab_gap, tab_y, tab_w, 26.0);
        let w_hov = interactive && w_tab_r.contains(pointer.x, pointer.y);
        let i_hov = interactive && i_tab_r.contains(pointer.x, pointer.y);
        draw_button(
            surface,
            w_tab_r,
            "WEAPONS",
            self.tab == WheelTab::Weapons,
            w_hov,
            true,
            theme,
        );
        draw_button(
            surface,
            i_tab_r,
            "ITEMS",
            self.tab == WheelTab::Items,
            i_hov,
            true,
            theme,
        );
        if interactive && pointer.left_pressed {
            if w_hov {
                self.tab = WheelTab::Weapons;
                self.hovered_index = None;
            } else if i_hov {
                self.tab = WheelTab::Items;
                self.hovered_index = None;
            }
        }

        if trunk_on {
            let badge_x = tab_x + total_tab_w + 12.0;
            let badge_w = 112.0;
            surface.rect(
                badge_x,
                tab_y + 1.0,
                badge_w,
                24.0,
                theme.accent.with_alpha(0.22).to_array(),
                5.0,
            );
            surface.outline(
                badge_x,
                tab_y + 1.0,
                badge_w,
                24.0,
                theme.accent.to_array(),
                5.0,
                1.0,
            );
            surface.text(
                badge_x + badge_w * 0.5,
                tab_y + 6.0,
                "TRUNK ACCESS",
                0.62,
                theme.accent.to_array(),
                1,
            );
        }

        // Compute directional hovered wedge (always fixed 8 slots clockwise from 12:00).
        // No outer radius clamp so flicking the mouse to any screen corner selects that wedge!
        let bar_y = (cy + card_r - 6.0).min(sh - 38.0);
        let in_top_controls = r_badge.contains(pointer.x, pointer.y)
            || w_tab_r.contains(pointer.x, pointer.y)
            || i_tab_r.contains(pointer.x, pointer.y);
        let in_bottom_controls =
            pointer.y >= bar_y - 4.0 && pointer.y <= bar_y + 30.0 && (pointer.x - cx).abs() <= 270.0;
        let dx = pointer.x - cx;
        let dy = pointer.y - cy;
        let hovered_idx = if interactive {
            let idx_opt = radial_hover_sector(dx, dy, inner_r, in_top_controls || in_bottom_controls);
            if let Some(idx) = idx_opt {
                if self.tab_held && self.hovered_index.is_some() && self.hovered_index != Some(idx) {
                    self.tab_sector_changed = true;
                }
                self.hovered_index = Some(idx);
            }
            idx_opt
        } else {
            None
        };

        let slots = match self.tab {
            WheelTab::Weapons => build_weapons_slots(weapons),
            WheelTab::Items => build_items_slots(weapons),
        };

        // Per-slot scroll wheel cycling (when hovering a slot with >1 item).
        if interactive && pointer.wheel != 0 {
            if let Some(h_idx) = hovered_idx.or(self.hovered_index) {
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

        let display_idx = hovered_idx
            .or(self.hovered_index)
            .or_else(|| {
                slots.iter().position(|s| {
                    s.items
                        .iter()
                        .any(|e| e.is_active(weapons.current_hash, weapons.ped_armor))
                })
            })
            .unwrap_or(0);

        let sector_span = TAU / WHEEL_SLOTS as f32;
        let gap_rad = 0.032_f32;
        for (i, slot) in slots.iter().enumerate() {
            let center_ang = -FRAC_PI_2 + i as f32 * sector_span;
            let a0 = center_ang - sector_span * 0.5 + gap_rad * 0.5;
            let a1 = center_ang + sector_span * 0.5 - gap_rad * 0.5;
            let is_hov = hovered_idx == Some(i);
            let sub_idx = if slot.items.is_empty() {
                0
            } else {
                cursors[i].min(slot.items.len() - 1)
            };
            let sel_entry = slot.items.get(sub_idx);
            let is_eq = sel_entry
                .is_some_and(|e| e.is_active(weapons.current_hash, weapons.ped_armor));

            let fill = if is_hov {
                theme.accent.with_alpha(0.38).to_array()
            } else if is_eq {
                theme.accent.with_alpha(0.22).to_array()
            } else if slot.items.is_empty() {
                theme.surface_bg.with_alpha(0.42).to_array()
            } else {
                theme.surface_bg.with_alpha(0.80).to_array()
            };
            draw_annular_sector(surface, cx, cy, inner_r + 6.0, outer_r, a0, a1, fill);

            if is_hov || is_eq {
                let rim_col = if is_hov {
                    theme.accent.to_array()
                } else {
                    theme.accent.with_alpha(0.75).to_array()
                };
                draw_annular_sector(surface, cx, cy, outer_r - 4.0, outer_r + 2.0, a0, a1, rim_col);
            }

            let mid_r = (inner_r + outer_r) * 0.52;
            let wx = cx + center_ang.cos() * mid_r;
            let wy = cy + center_ang.sin() * mid_r;
            let badge_w = 136.0_f32;
            let badge_h = 52.0_f32;
            let br = Rect::new(wx - badge_w * 0.5, wy - badge_h * 0.5, badge_w, badge_h);

            let card_bg = if is_hov {
                theme.surface_alt.with_alpha(0.95)
            } else if slot.items.is_empty() {
                theme.surface_bg.with_alpha(0.40)
            } else {
                theme.surface_bg.with_alpha(0.78)
            };
            surface.rect(br.x, br.y, br.w, br.h, card_bg.to_array(), 7.0);
            surface.outline(
                br.x,
                br.y,
                br.w,
                br.h,
                if is_hov || is_eq {
                    theme.accent.to_array()
                } else {
                    theme.surface_border.with_alpha(if slot.items.is_empty() { 0.45 } else { 0.80 }).to_array()
                },
                7.0,
                if is_hov { 1.8 } else { 1.0 },
            );

            // Top micro category tag.
            surface.text(
                wx,
                br.y + 4.0,
                slot.title,
                0.56,
                if is_hov || is_eq {
                    theme.accent.to_array()
                } else {
                    theme.text_muted.to_array()
                },
                1,
            );

            if let Some(entry) = sel_entry {
                surface.text(
                    wx,
                    br.y + 18.0,
                    entry.name(),
                    0.68,
                    theme.text_primary.to_array(),
                    1,
                );
                let sub = entry.sublabel(weapons.ped_armor);
                let bottom_text = if slot.items.len() > 1 {
                    format!("< {}  [{}/{}] >", sub, sub_idx + 1, slot.items.len())
                } else {
                    sub
                };
                surface.text(
                    wx,
                    br.y + 34.0,
                    &bottom_text,
                    0.58,
                    if is_hov || is_eq {
                        theme.accent.to_array()
                    } else {
                        theme.text_muted.to_array()
                    },
                    1,
                );
                if interactive && pointer.left_pressed && (is_hov || br.contains(pointer.x, pointer.y)) {
                    if let Some(cmd) = entry.command() {
                        command = Some(cmd);
                        self.tab_action_fired = true;
                    }
                }
            } else {
                let empty_label = if self.tab == WheelTab::Items && i == 3 && !trunk_on {
                    "AT TRUNK"
                } else {
                    "+"
                };
                let empty_scale = if self.tab == WheelTab::Items && i == 3 && !trunk_on {
                    0.56
                } else {
                    0.95
                };
                surface.text(
                    wx,
                    br.y + 22.0,
                    empty_label,
                    empty_scale,
                    theme.text_muted.with_alpha(0.55).to_array(),
                    1,
                );
            }
        }

        // Crisp center hub circle showing selected slot summary.
        surface.circle(cx, cy, inner_r, theme.surface_bg.with_alpha(0.95).to_array(), 0.0);
        surface.circle(cx, cy, inner_r, theme.accent.to_array(), 2.0);
        let sel_slot = &slots[display_idx.min(WHEEL_SLOTS - 1)];
        let sel_sub_idx = if sel_slot.items.is_empty() {
            0
        } else {
            cursors[display_idx.min(WHEEL_SLOTS - 1)].min(sel_slot.items.len() - 1)
        };
        fonts.draw_heading(
            surface,
            cx - 34.0,
            cy - 36.0,
            sel_slot.title,
            12.0,
            theme.accent,
        );
        if let Some(sel) = sel_slot.items.get(sel_sub_idx) {
            surface.text(cx, cy - 10.0, sel.name(), 0.78, theme.text_primary.to_array(), 1);
            let sub = sel.sublabel(weapons.ped_armor);
            let hub_sub = if sel_slot.items.len() > 1 {
                format!("{sub}  ({}/{})", sel_sub_idx + 1, sel_slot.items.len())
            } else {
                sub
            };
            surface.text(cx, cy + 12.0, &hub_sub, 0.70, theme.text_muted.to_array(), 1);
        } else {
            surface.text(cx, cy - 8.0, "EMPTY", 0.76, theme.text_muted.to_array(), 1);
            surface.text(
                cx,
                cy + 12.0,
                match self.tab {
                    WheelTab::Weapons => "WEAPONS",
                    WheelTab::Items => "GEAR",
                },
                0.62,
                theme.text_muted.with_alpha(0.7).to_array(),
                1,
            );
        }

        // Bottom contextual action bar.
        let mut actions: Vec<(String, f32, Option<WeaponCommand>, bool)> = Vec::new();
        if self.tab == WheelTab::Weapons && trunk_on {
            actions.push((
                "[F] Stow Longarms".to_owned(),
                138.0,
                Some(WeaponCommand::StowLongarms),
                true,
            ));
            actions.push((
                "[E] Refill Ammo".to_owned(),
                122.0,
                Some(WeaponCommand::TakeAmmoPack),
                false,
            ));
            if trunk_on {
                actions.push((
                    if weapons.trunk_door_open {
                        "Close Trunk".to_owned()
                    } else {
                        "Open Trunk".to_owned()
                    },
                    104.0,
                    Some(WeaponCommand::ToggleTrunkDoor),
                    false,
                ));
            }
        } else if self.tab == WheelTab::Items
            && let Some(sel) = sel_slot.items.get(sel_sub_idx)
            && let Some(cmd) = sel.command()
        {
            actions.push((
                format!("[E] {}", sel.action_label()),
                136.0,
                Some(cmd),
                true,
            ));
        }

        let gap = 8.0_f32;
        let switch_w = 132.0_f32;
        let total_w = actions.iter().map(|a| a.1 + gap).sum::<f32>() + switch_w;
        let mut bx = cx - total_w * 0.5;
        for (label, bw, cmd_opt, accent) in actions {
            let r = Rect::new(bx, bar_y, bw, 26.0);
            let hov = interactive && r.contains(pointer.x, pointer.y);
            draw_button(surface, r, &label, accent, hov, true, theme);
            if interactive && pointer.left_pressed && hov {
                command = cmd_opt;
                if command.is_some() {
                    self.tab_action_fired = true;
                }
            }
            bx += bw + gap;
        }
        let sw_r = Rect::new(bx, bar_y, switch_w, 26.0);
        let sw_hov = interactive && sw_r.contains(pointer.x, pointer.y);
        draw_button(surface, sw_r, "Switch -> Hotbar", false, sw_hov, true, theme);
        if interactive && pointer.left_pressed && sw_hov {
            self.style = WeaponStyle::Hotbar;
        }

        // Bottom-left quick-use Medicine cards ([F] Zombix, [G] Adrenaline) matching vanilla.
        let meds: Vec<&InventoryItemEntry> = weapons
            .inventory_items
            .iter()
            .filter(|it| it.category == WheelCategory::Medicine && it.quantity > 0)
            .take(2)
            .collect();
        if !meds.is_empty() {
            let card_w = 104.0_f32;
            let card_h = 56.0_f32;
            let card_gap = 10.0_f32;
            let base_x = 24.0_f32;
            // Position above the bottom-left minimap so quick-use cards never overlap the radar.
            let base_y = (sh * 0.64).min(sh - card_h - 210.0).max(16.0);
            let keys = ["F", "G"];
            for (idx, med) in meds.iter().enumerate() {
                let r = Rect::new(base_x + idx as f32 * (card_w + card_gap), base_y, card_w, card_h);
                let hov = interactive && r.contains(pointer.x, pointer.y);
                let bg = if hov {
                    theme.surface_alt.with_alpha(0.95)
                } else {
                    theme.surface_bg.with_alpha(0.84)
                };
                surface.rect(r.x, r.y, r.w, r.h, bg.to_array(), 6.0);
                surface.outline(
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    if hov {
                        theme.accent.to_array()
                    } else {
                        theme.surface_border.to_array()
                    },
                    6.0,
                    if hov { 1.6 } else { 1.0 },
                );
                surface.text(
                    r.x + r.w * 0.5,
                    r.y + 8.0,
                    &med.name,
                    0.62,
                    theme.text_primary.to_array(),
                    1,
                );
                surface.text(
                    r.x + r.w * 0.5,
                    r.y + 28.0,
                    &format!("x{}  [{}]", med.quantity, keys[idx]),
                    0.60,
                    theme.accent.to_array(),
                    1,
                );
                if interactive && pointer.left_pressed && hov {
                    if let Some(cmd) = WheelSlotEntry::Inventory(med).command() {
                        command = Some(cmd);
                        self.tab_action_fired = true;
                    }
                }
            }
        }

        command
    }

    /// 1:1 custom GPU radial wheel rendered directly from the live `HUD_QUICK_SELECT` (`0x2c790e9c`)
    /// widget tree snapshot while the stock wheel visuals are alpha-hidden (`apply_color 0x00FFFFFF`).
    /// Zero inventory heuristics: all slots, outfits, counts, medicine cards, stats, and actions
    /// come 100% natively from the engine.
    pub fn qs_prev_left_down(&self) -> bool {
        self.qs_prev_left_down
    }

    pub fn sync_qs_left_down(&mut self, down: bool) {
        self.qs_prev_left_down = down;
    }

    pub fn render_from_quick_select(
        &mut self,
        surface: &Overlay,
        _fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        left_down: bool,
        theme: &ResolvedTheme,
        qs: &QuickSelectSnapshot,
    ) -> Option<QuickSelectAction> {
        let left_pressed = left_down && !self.qs_prev_left_down;
        self.qs_prev_left_down = left_down;
        let mut action = None;
        if !qs.open {
            return None;
        }
        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);
        let cx = sw * 0.5;
        let cy = sh * 0.5;
        let inner_r = (sh * 0.115).clamp(66.0, 92.0);
        let outer_r = (sh * 0.305).clamp(178.0, 255.0);

        // Subtle radial focus dim over gameplay.
        surface.rect(0.0, 0.0, sw, sh, [0.02, 0.03, 0.06, 0.34], 0.0);

        // Top 2-tab strip: [R] WEAPONS | ITEMS.
        let tab_y = (cy - outer_r - 50.0).max(18.0);
        let tab_w = 118.0_f32;
        let tab_gap = 8.0_f32;
        let total_tab_w = tab_w * 2.0 + tab_gap;
        let tab_x = cx - total_tab_w * 0.5;

        let r_badge = Rect::new(tab_x - 36.0, tab_y + 1.0, 26.0, 24.0);
        surface.rect(
            r_badge.x,
            r_badge.y,
            r_badge.w,
            r_badge.h,
            theme.surface_alt.with_alpha(0.92).to_array(),
            5.0,
        );
        surface.outline(
            r_badge.x,
            r_badge.y,
            r_badge.w,
            r_badge.h,
            theme.surface_border.to_array(),
            5.0,
            1.0,
        );
        surface.text(
            r_badge.x + r_badge.w * 0.5,
            r_badge.y + 5.0,
            "R",
            0.70,
            theme.text_primary.to_array(),
            1,
        );

        let w_tab_r = Rect::new(tab_x, tab_y, tab_w, 26.0);
        let i_tab_r = Rect::new(tab_x + tab_w + tab_gap, tab_y, tab_w, 26.0);
        let w_tab_hov = w_tab_r.contains(pointer.x, pointer.y);
        let i_tab_hov = i_tab_r.contains(pointer.x, pointer.y);
        draw_button(
            surface,
            w_tab_r,
            "WEAPONS",
            qs.tab == QuickSelectTab::Weapons,
            w_tab_hov,
            true,
            theme,
        );
        draw_button(
            surface,
            i_tab_r,
            "ITEMS",
            qs.tab == QuickSelectTab::Items,
            i_tab_hov,
            true,
            theme,
        );
        if left_pressed {
            if w_tab_hov && qs.tab != QuickSelectTab::Weapons {
                action = Some(QuickSelectAction::ToggleTab);
            } else if i_tab_hov && qs.tab != QuickSelectTab::Items {
                action = Some(QuickSelectAction::ToggleTab);
            }
        }

        let slot_titles: [&str; WHEEL_SLOTS] = match qs.tab {
            QuickSelectTab::Weapons => [
                "SIDEARM",
                "SIDEARM 2",
                "UNARMED",
                "EQUIPMENT",
                "LONGARM 2",
                "MELEE",
                "LONGARM",
                "EXPLOSIVES",
            ],
            QuickSelectTab::Items => [
                "MASK",
                "GEAR",
                "HAT",
                "OUTFITS",
                "ACCESSORY",
                "BODY ARMOR",
                "GLASSES",
                "SMOKES & DRUGS",
            ],
        };

        let hovered = qs
            .selected_slot
            .or_else(|| radial_hover_sector(pointer.x - cx, pointer.y - cy, inner_r * 0.55, false));
        if left_pressed
            && action.is_none()
            && qs.tab == QuickSelectTab::Items
            && let Some(h) = hovered
            && qs.slots[h.min(WHEEL_SLOTS - 1)].occupied
        {
            action = Some(QuickSelectAction::ActivateItem);
        }
        let step = TAU / WHEEL_SLOTS as f32;

        for (i, slot) in qs.slots.iter().enumerate() {
            let center_ang = -FRAC_PI_2 + i as f32 * step;
            let a0 = center_ang - step * 0.46;
            let a1 = center_ang + step * 0.46;
            let is_hov = hovered == Some(i);
            let is_on = slot.sublabel.contains("ON") || slot.has_badge;
            let active_green = crate::theme::ColorRgba::new(0.28, 0.86, 0.56, 1.0);

            // Only the hovered wedge gets the bright accent fill & outer rim so active/worn
            // items never look simultaneously selected.
            let fill = if is_hov {
                theme.accent.with_alpha(0.36).to_array()
            } else if !slot.occupied {
                theme.surface_bg.with_alpha(0.42).to_array()
            } else {
                theme.surface_bg.with_alpha(0.84).to_array()
            };
            draw_annular_sector(surface, cx, cy, inner_r + 6.0, outer_r, a0, a1, fill);

            if is_hov {
                draw_annular_sector(
                    surface,
                    cx,
                    cy,
                    outer_r - 4.0,
                    outer_r + 2.0,
                    a0,
                    a1,
                    theme.accent.to_array(),
                );
            }

            let mid_r = (inner_r + outer_r) * 0.52;
            let wx = cx + center_ang.cos() * mid_r;
            let wy = cy + center_ang.sin() * mid_r;
            let badge_w = 136.0_f32;
            let badge_h = 52.0_f32;
            let br = Rect::new(wx - badge_w * 0.5, wy - badge_h * 0.5, badge_w, badge_h);

            let card_bg = if is_hov {
                theme.surface_alt.with_alpha(0.95)
            } else if !slot.occupied {
                theme.surface_bg.with_alpha(0.40)
            } else {
                theme.surface_bg.with_alpha(0.84)
            };
            surface.rect(br.x, br.y, br.w, br.h, card_bg.to_array(), 7.0);
            surface.outline(
                br.x,
                br.y,
                br.w,
                br.h,
                if is_hov {
                    theme.accent.to_array()
                } else if is_on {
                    active_green.with_alpha(0.75).to_array()
                } else {
                    theme
                        .surface_border
                        .with_alpha(if slot.occupied { 0.80 } else { 0.45 })
                        .to_array()
                },
                7.0,
                if is_hov {
                    1.8
                } else if is_on {
                    1.2
                } else {
                    1.0
                },
            );

            if is_on && !is_hov {
                surface.circle(br.x + br.w - 9.0, br.y + 9.0, 3.0, active_green.to_array(), 0.0);
            }

            surface.text(
                wx,
                br.y + 6.0,
                slot_titles[i],
                0.56,
                if is_hov {
                    theme.accent.to_array()
                } else {
                    theme.text_muted.to_array()
                },
                1,
            );

            if slot.occupied {
                let main_text = if !slot.sublabel.is_empty() {
                    slot.sublabel.as_str()
                } else if slot.has_badge {
                    "ACTIVE"
                } else {
                    "EQUIPPED"
                };
                surface.text(
                    wx,
                    br.y + 24.0,
                    main_text,
                    0.76,
                    if is_on {
                        active_green.to_array()
                    } else {
                        theme.text_primary.to_array()
                    },
                    1,
                );
            } else {
                surface.text(
                    wx,
                    br.y + 22.0,
                    "+",
                    0.95,
                    theme.text_muted.with_alpha(0.55).to_array(),
                    1,
                );
            }
        }

        // Center hub.
        surface.circle(
            cx,
            cy,
            inner_r,
            theme.surface_bg.with_alpha(0.95).to_array(),
            0.0,
        );
        surface.circle(cx, cy, inner_r, theme.accent.to_array(), 2.0);
        let hub_title = if !qs.center_title.is_empty() {
            qs.center_title.as_str()
        } else if let Some(h) = hovered {
            slot_titles[h.min(WHEEL_SLOTS - 1)]
        } else {
            match qs.tab {
                QuickSelectTab::Weapons => "WEAPONS",
                QuickSelectTab::Items => "ITEMS",
            }
        };
        let hub_sub = if !qs.center_subtitle.is_empty() {
            qs.center_subtitle.as_str()
        } else if let Some(h) = hovered {
            qs.slots[h.min(WHEEL_SLOTS - 1)].sublabel.as_str()
        } else {
            ""
        };
        surface.text(
            cx,
            cy - 20.0,
            hub_title,
            0.84,
            theme.accent.to_array(),
            1,
        );
        if !hub_sub.is_empty() {
            surface.text(
                cx,
                cy + 8.0,
                hub_sub,
                0.70,
                theme.text_primary.to_array(),
                1,
            );
        }

        // Bottom-left Medicine quick-use cards ([F] / [G]) positioned cleanly above minimap.
        let med_keys = ["F", "G"];
        let med_names = ["HEALTH", "BOOST"];
        let card_w = 104.0_f32;
        let card_h = 56.0_f32;
        let card_gap = 10.0_f32;
        let base_x = 24.0_f32;
        let base_y = (sh * 0.64).min(sh - card_h - 210.0).max(16.0);
        for (idx, med) in qs.medicine.iter().enumerate() {
            if !med.present {
                continue;
            }
            let r = Rect::new(
                base_x + idx as f32 * (card_w + card_gap),
                base_y,
                card_w,
                card_h,
            );
            let med_hov = r.contains(pointer.x, pointer.y);
            if left_pressed && med_hov {
                action = Some(if idx == 0 {
                    QuickSelectAction::UseHealth
                } else {
                    QuickSelectAction::UseBoost
                });
            }
            surface.rect(
                r.x,
                r.y,
                r.w,
                r.h,
                if med_hov {
                    theme.surface_alt.with_alpha(0.95).to_array()
                } else {
                    theme.surface_bg.with_alpha(0.86).to_array()
                },
                6.0,
            );
            surface.outline(
                r.x,
                r.y,
                r.w,
                r.h,
                if med_hov {
                    theme.accent.to_array()
                } else {
                    theme.surface_border.to_array()
                },
                6.0,
                if med_hov { 1.6 } else { 1.0 },
            );
            surface.text(
                r.x + r.w * 0.5,
                r.y + 8.0,
                med_names[idx],
                0.60,
                theme.text_primary.to_array(),
                1,
            );
            let qty = if med.qty_text.is_empty() {
                format!("[{}]", med_keys[idx])
            } else {
                format!("x{}  [{}]", med.qty_text, med_keys[idx])
            };
            surface.text(
                r.x + r.w * 0.5,
                r.y + 28.0,
                &qty,
                0.62,
                theme.accent.to_array(),
                1,
            );
        }

        // Bottom prompts strip (directly from HUD_QUICK_SELECT).
        if !qs.prompts.is_empty() {
            let line = qs.prompts.join("   |   ");
            surface.text(
                cx,
                (cy + outer_r + 34.0).min(sh - 28.0),
                &line,
                0.64,
                theme.text_muted.to_array(),
                1,
            );
        }

        action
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
            self.style = WeaponStyle::RadialWheel;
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
        let r_corner = (theme.corner_radius * 0.65).clamp(4.0, 10.0);

        for (i, w) in weapons.weapons.iter().take(count).enumerate() {
            let cr = Rect::new(ix + i as f32 * (card_w + gap), cy, card_w, ch);
            let hovered = interactive && cr.contains(pointer.x, pointer.y);
            let equipped = w.hash == weapons.current_hash;

            let bg = if equipped {
                theme.accent.with_alpha(0.26)
            } else if hovered {
                theme.accent_soft
            } else {
                theme.surface_alt
            };
            let border = if equipped || hovered {
                theme.accent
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
                if equipped || hovered { 1.6 } else { 1.0 },
            );

            let badge = format!("{i}");
            surface.rect(
                cr.x + 6.0,
                cr.y + 6.0,
                20.0,
                18.0,
                if equipped {
                    theme.accent.to_array()
                } else {
                    theme.surface_bg.with_alpha(0.85).to_array()
                },
                4.0,
            );
            surface.text(
                cr.x + 16.0,
                cr.y + 8.0,
                &badge,
                0.72,
                if equipped {
                    [0.04, 0.06, 0.10, 1.0]
                } else {
                    theme.text_muted.to_array()
                },
                1,
            );

            surface.text(
                cr.x + cr.w * 0.5,
                cr.y + ch * 0.44 - 4.0,
                &w.name,
                0.76,
                theme.text_primary.to_array(),
                1,
            );

            let ammo_str = if w.is_unarmed {
                "Holster".to_owned()
            } else if w.ammo >= 0 {
                format!("Ammo: {}", w.ammo)
            } else {
                "Ready".to_owned()
            };
            surface.text(
                cr.x + cr.w * 0.5,
                cr.y + ch - 20.0,
                &ammo_str,
                0.70,
                if equipped {
                    theme.accent.to_array()
                } else {
                    theme.text_muted.to_array()
                },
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

/// Draws a smooth GPU-triangulated annular wedge between radii `r_in..r_out` and angles `a0..a1`.
fn draw_annular_sector(
    surface: &Overlay,
    cx: f32,
    cy: f32,
    r_in: f32,
    r_out: f32,
    a0: f32,
    a1: f32,
    color: [f32; 4],
) {
    let steps = 10usize;
    let mut verts = Vec::with_capacity((steps + 1) * 2);
    let mut indices = Vec::with_capacity(steps * 6);
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let a = a0 + (a1 - a0) * t;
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
            indices.extend_from_slice(&[base, base + 1, base + 3, base, base + 3, base + 2]);
        }
    }
    surface.draw_mesh(0, &verts, &indices);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_weapon(hash: u32, name: &str, cat: WheelCategory, is_unarmed: bool, is_tool: bool, in_trunk: bool) -> WeaponEntry {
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
