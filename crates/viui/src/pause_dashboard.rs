//! Full Custom PC ESC Menu with a **Top-Aligned Horizontal Navigation Bar** (distinctly PC-native
//! instead of the stock left-aligned console sidebar), plus a centered 4-column PC Command Hub
//! showing live session telemetry, VIUI modules, theme packs, and UI layout overrides.

use pengvin_mod::input::{
    Input, PAD_A, PAD_DPAD_DOWN, PAD_DPAD_LEFT, PAD_DPAD_RIGHT, PAD_DPAD_UP,
    VK_LSHIFT, VK_RSHIFT, VK_SHIFT, VK_TAB,
};
use pengvin_mod::overlay::Overlay;

use crate::fwui_hooks::{PauseActivitySnapshot, PauseNavTarget, PauseProviderSnapshot, PauseRowInfo, PauseRowKind};
use crate::input::PointerFrame;
use crate::luau_runtime::MenuKeys;

const CARDS: [(&str, PauseNavTarget); 3] = [
    ("Save Game", PauseNavTarget::SaveGame),
    ("Load Game", PauseNavTarget::LoadGame),
    ("New Game", PauseNavTarget::NewGame),
];
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell};
use crate::state::{RadioSnapshot, VehicleSnapshot, WeaponSnapshot};
use crate::theme::{PackManager, ResolvedTheme};

#[derive(Clone, Debug, Default)]
pub struct PauseDashboardOutput {
    pub resume_game: bool,
    pub drawer_back: bool,
    open_game: bool,
    pub activate_native: Option<PauseNavTarget>,
    pub activate_row: Option<PauseRowInfo>,
    pub open_editor: bool,
    pub toggle_vehicle: bool,
    pub toggle_radio: bool,
    pub toggle_weapons: bool,
    pub toggle_replace_esc: bool,
    pub toggle_custom_settings: bool,
    pub toggle_custom_saveload: bool,
    pub toggle_custom_photo: bool,
    pub toggle_replace_wheel: bool,
    pub toggle_modular_hud: bool,
    pub pack_changed: bool,
}

enum TopBtn<'a> {
    Resume,
    Native(PauseNavTarget),
    Live(&'a PauseRowInfo),
}

impl TopBtn<'_> {
    fn enabled(&self) -> bool {
        !matches!(self, Self::Live(row) if !row.actionable())
    }

    fn activate(&self, out: &mut PauseDashboardOutput) {
        if !self.enabled() {
            return;
        }
        match self {
            Self::Resume => out.resume_game = true,
            Self::Native(PauseNavTarget::Game) => out.open_game = true,
            Self::Live(row) if crate::fwui_hooks::core_pause_target(row.id) == Some(PauseNavTarget::Game) => out.open_game = true,
            Self::Native(target) => out.activate_native = Some(*target),
            Self::Live(row) => out.activate_row = Some((*row).clone()),
        }
    }
}

type TopItem<'a> = (&'a str, TopBtn<'a>, bool);

fn top_items(rows: &[PauseRowInfo], preview: bool) -> Vec<TopItem<'_>> {
    let mut items = vec![("Resume", TopBtn::Resume, false)];
    for row in rows.iter().filter(|row| row.kind == PauseRowKind::Core) {
        let label = if row.label.is_empty() {
            "Action"
        } else {
            &row.label
        };
        items.push((label, TopBtn::Live(row), row.is_danger));
    }
    if preview && items.len() == 1 {
        for (label, target, danger) in [
            ("Map", PauseNavTarget::Map, false),
            ("Game", PauseNavTarget::Game, false),
            ("Photo", PauseNavTarget::PhotoStudio, false),
            ("Settings", PauseNavTarget::Settings, false),
            ("PengVIn", PauseNavTarget::Pengvin, false),
            ("Help", PauseNavTarget::Help, false),
            ("Exit", PauseNavTarget::ExitGame, true),
        ] {
            items.push((label, TopBtn::Native(target), danger));
        }
    }
    items
}

#[derive(Default)]
struct TopFocus {
    index: usize,
    held: u32,
}

impl TopFocus {
    fn cycle(&mut self, items: &[TopItem<'_>], backwards: bool) {
        let step = if backwards { items.len() - 1 } else { 1 };
        for _ in 0..items.len() {
            self.index = (self.index + step) % items.len();
            if items[self.index].1.enabled() { break; }
        }
    }

    fn update(&mut self, items: &[TopItem<'_>], held: u32, out: &mut PauseDashboardOutput) {
        let pressed = held & !self.held;
        self.held = held;
        // Resume is always present. Drop stale focus without confirming a different action.
        if !items.get(self.index).is_some_and(|item| item.1.enabled()) {
            self.index = 0;
            return;
        }
        let backwards = pressed & (PAD_DPAD_UP | PAD_DPAD_LEFT) != 0;
        if backwards || pressed & (PAD_DPAD_DOWN | PAD_DPAD_RIGHT) != 0 {
            self.cycle(items, backwards);
        } else if pressed & PAD_A != 0 {
            items[self.index].1.activate(out);
        }
    }
}

fn navigation_buttons(input: Input) -> u32 {
    let mut buttons = input.pad_state(0).map_or(0, |pad| pad.buttons);
    if input.is_key_down(VK_TAB) {
        buttons |= if input.is_key_down(VK_SHIFT)
            || input.is_key_down(VK_LSHIFT)
            || input.is_key_down(VK_RSHIFT)
        {
            PAD_DPAD_LEFT
        } else {
            PAD_DPAD_RIGHT
        };
    }
    buttons
}

pub struct PauseDashboard {
    pub activity: PauseActivitySnapshot,
    pub provider: Option<PauseProviderSnapshot>,
    focus: TopFocus,
    local_game: bool,
    row: Option<usize>,
    pub enabled: bool,
    pub replace_stock: bool,
    pub force_preview: bool,
    activity_scroll: f32,
}

impl Default for PauseDashboard {
    fn default() -> Self {
        Self::new(true, true)
    }
}

impl PauseDashboard {
    pub(crate) fn game_enabled(&self, target: PauseNavTarget, live_rows: &[PauseRowInfo]) -> bool {
        if self.provider.and_then(|p| p.available(target)) == Some(false) {
            return false;
        }
        let action = match target {
            PauseNavTarget::SaveGame => Some("save"),
            PauseNavTarget::LoadGame => Some("load"),
            PauseNavTarget::NewGame => Some("new"),
            _ => None,
        };
        if let Some(action) = action
            && let Some(row) = live_rows
                .iter()
                .find(|r| r.kind == PauseRowKind::GameSubdrawer && r.game_action == Some(action))
        {
            return row.actionable();
        }
        true
    }

    fn activity_badge(&self) -> &'static str {
        if self.activity.is_active() { "LIVE" } else { "IDLE" }
    }

    pub fn new(enabled: bool, replace_stock: bool) -> Self {
        Self {
            enabled,
            replace_stock,
            force_preview: false,
            activity: PauseActivitySnapshot::default(),
            provider: None,
            focus: TopFocus::default(),
            local_game: false,
            row: None,
            activity_scroll: 0.0,
        }
    }

    pub fn reset_focus(&mut self) {
        self.focus = TopFocus::default();
        self.local_game = false;
        self.row = None;
    }

    pub fn leave_game(&mut self) -> bool {
        if !self.local_game { return false; }
        self.local_game = false;
        self.row = None;
        true
    }

    fn open_local_game(&mut self, rows: &[PauseRowInfo]) {
        self.local_game = true;
        self.row = None;
        self.game_keys(MenuKeys::default(), rows, &mut PauseDashboardOutput::default());
    }

    fn game_keys(&mut self, keys: MenuKeys, rows: &[PauseRowInfo], out: &mut PauseDashboardOutput) {
        let n = CARDS.len() + self.activity.actions.len();
        let enabled = |i: usize| if i < CARDS.len() {
            self.game_enabled(CARDS[i].1, rows)
        } else {
            self.activity.actions.get(i - CARDS.len()).is_some_and(PauseRowInfo::actionable)
        };
        let old = self.row.filter(|&i| enabled(i));
        let next = if keys.up || keys.down {
            let start = old.unwrap_or(if keys.up { 0 } else { n - 1 });
            (1..=n).map(|d| if keys.up { (start + n - d) % n } else { (start + d) % n }).find(|&i| enabled(i))
        } else {
            old.or_else(|| (0..n).find(|&i| enabled(i)))
        };
        if keys.enter && let Some(i) = next && (self.row.is_none() || old == next) {
            if let Some((_, target)) = CARDS.get(i) {
                out.activate_native = Some(*target);
            } else {
                out.activate_row = Some(self.activity.actions[i - CARDS.len()].clone());
            }
        }
        self.row = next;
    }

    pub fn is_visible(&self, pause_root_active: bool) -> bool {
        (self.enabled && pause_root_active) || self.force_preview
    }

    /// Screen rectangle of the vanilla-mode side dock overlay so `passive_capture_zone` and
    /// `render_side_dock` share exact pixel bounds.
    pub fn side_dock_rect(sw: f32, sh: f32) -> Rect {
        let sw = sw.max(640.0);
        let sh = sh.max(360.0);
        let card_w = (sw * 0.28).clamp(320.0, 420.0);
        let card_h = 342.0_f32;
        let x = (sw * 0.56).min(sw - card_w - 28.0).max(sw * 0.40);
        let y = ((sh - card_h) * 0.46).clamp(56.0, (sh - card_h - 24.0).max(56.0));
        Rect::new(x, y, card_w, card_h)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_and_interact(
        &mut self,
        keys: MenuKeys,
        native_game: bool,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        packs: &mut PackManager,
        theme: &ResolvedTheme,
        pause_root_active: bool,
        custom_settings_on: bool,
        custom_saveload_on: bool,
        custom_photo_on: bool,
        replace_wheel_on: bool,
        hud_mode_label: &str,
        hud_mode_on: bool,
        vehicle: &VehicleSnapshot,
        radio: &RadioSnapshot,
        weapons: &WeaponSnapshot,
        live_rows: &[PauseRowInfo],
        input: Input,
        interactive: bool,
    ) -> PauseDashboardOutput {
        let mut out = PauseDashboardOutput::default();
        if !native_game && !self.is_visible(pause_root_active) {
            return out;
        }

        if self.replace_stock {
            self.render_top_bar_esc(
                if interactive { keys } else { MenuKeys::default() },
                native_game,
                surface,
                fonts,
                pointer,
                packs,
                theme,
                custom_settings_on,
                custom_saveload_on,
                custom_photo_on,
                replace_wheel_on,
                hud_mode_label,
                hud_mode_on,
                vehicle,
                radio,
                weapons,
                live_rows,
                input,
                interactive,
                &mut out,
            );
        } else {
            self.render_side_dock(
                surface,
                fonts,
                pointer,
                packs,
                theme,
                replace_wheel_on,
                interactive,
                &mut out,
            );
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn render_top_bar_esc(
        &mut self,
        keys: MenuKeys,
        native_game: bool,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        packs: &mut PackManager,
        theme: &ResolvedTheme,
        custom_settings_on: bool,
        custom_saveload_on: bool,
        custom_photo_on: bool,
        replace_wheel_on: bool,
        hud_mode_label: &str,
        hud_mode_on: bool,
        vehicle: &VehicleSnapshot,
        radio: &RadioSnapshot,
        weapons: &WeaponSnapshot,
        live_rows: &[PauseRowInfo],
        input: Input,
        interactive: bool,
        out: &mut PauseDashboardOutput,
    ) {
        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);

        // Full-screen frosted translucent backdrop (completely replaces stock Pause UI).
        surface.rect(
            0.0,
            0.0,
            sw,
            sh,
            theme.surface_bg.with_alpha(0.86).to_array(),
            0.0,
        );
        let wash = [
            theme.accent.with_alpha(0.18).to_array(),
            theme.accent.with_alpha(0.06).to_array(),
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ];
        surface.rect_gradient(0.0, 0.0, sw, sh, &wash);

        // 1. TOP-ALIGNED HORIZONTAL NAVIGATION BAR (PC-style top ribbon, clear of perf HUD).
        let bar_y = 44.0_f32;
        let bar_h = 62.0_f32;
        let bar_margin = (sw * 0.035).clamp(20.0, 56.0);
        let bar_w = sw - bar_margin * 2.0;
        let bar_rect = Rect::new(bar_margin, bar_y, bar_w, bar_h);

        surface.rect(
            bar_rect.x + 2.0,
            bar_rect.y + 4.0,
            bar_rect.w,
            bar_rect.h,
            [0.0, 0.0, 0.0, 0.42],
            12.0,
        );
        surface.rect(
            bar_rect.x,
            bar_rect.y,
            bar_rect.w,
            bar_rect.h,
            theme.surface_bg.with_alpha(0.95).to_array(),
            12.0,
        );
        surface.rect(
            bar_rect.x + 14.0,
            bar_rect.y + 1.0,
            (bar_rect.w - 28.0).max(0.0),
            2.5,
            theme.accent.to_array(),
            1.2,
        );
        surface.outline(
            bar_rect.x,
            bar_rect.y,
            bar_rect.w,
            bar_rect.h,
            theme.surface_border.to_array(),
            12.0,
            1.3,
        );

        let game_panels = || {
            let w = (bar_w - 16.) * 0.5;
            let game = Rect::new(bar_margin, bar_y + bar_h + 18., w, sh - 150.);
            (game, Rect::new(game.x + w + 16., game.y, w, game.h))
        };
        if native_game || self.local_game {
            fonts.draw_heading(surface, bar_rect.x + 20., bar_y + 20., "GAME", 21., theme.accent);
            let back = Rect::new(bar_rect.x + bar_w - 216., bar_y + 13., 200., 36.);
            let hover = interactive && back.contains(pointer.x, pointer.y);
            draw_button(surface, back, "Command Hub [Esc]", false, hover, true, theme);
            if hover && pointer.left_pressed {
                if native_game { out.drawer_back = true; } else { self.leave_game(); }
            }
            if !out.drawer_back && (native_game || self.local_game) {
                self.game_keys(keys, live_rows, out);
            }
            let (game, activity) = game_panels();
            self.draw_game(surface, fonts, pointer, theme, live_rows, game, activity, interactive,
                MenuKeys { enter: false, ..keys }, self.row, out);
            return;
        }

        // Brand tag on left of top bar.
        let brand_w = 104.0_f32;
        fonts.draw_heading(
            surface,
            bar_rect.x + 16.0,
            bar_rect.y + 10.0,
            "VIUI",
            18.0,
            theme.accent,
        );
        surface.text(bar_rect.x + 16., bar_rect.y + 36., "[Q] [E]", 0.75, theme.text_muted.to_array(), 0);
        surface.line(
            bar_rect.x + brand_w,
            bar_rect.y + 14.0,
            bar_rect.x + brand_w,
            bar_rect.y + bar_rect.h - 14.0,
            theme.surface_border.with_alpha(0.8).to_array(),
            1.0,
        );

        // Horizontal Top Navigation Buttons (live core rows when Pause is attached, static
        // fallback for preview mode).
        let top_items = top_items(live_rows, self.force_preview);
        if interactive {
            self.focus.update(&top_items, navigation_buttons(input), out);
            let count = 4 + packs.packs().len().min(4) + 9 + CARDS.len() + self.activity.actions.len();
            if keys.up || keys.down {
                self.row = match self.row {
                    None => Some(if keys.up { count - 1 } else { 0 }),
                    Some(0) if keys.up => None,
                    Some(i) if keys.up => Some(i - 1),
                    Some(i) => (i + 1 < count).then_some(i + 1),
                };
            }
            if keys.tab_prev || keys.tab_next || (self.row.is_none() && (keys.left || keys.right)) {
                self.row = None;
                self.focus.cycle(&top_items, keys.tab_prev || keys.left);
            } else if keys.enter && self.row.is_none() {
                top_items[self.focus.index].1.activate(out);
            }
        }

        let nav_x = bar_rect.x + brand_w + 12.0;
        let nav_w = (bar_rect.w - brand_w - 24.0).max(320.0);
        let gap = 7.0;
        let btn_w =
            (nav_w - gap * (top_items.len() as f32 - 1.0)) / top_items.len().max(1) as f32;
        let btn_y = bar_rect.y + 13.0;
        let btn_h = 36.0;

        for (i, (label, action, is_danger)) in top_items.into_iter().enumerate() {
            let r = Rect::new(nav_x + i as f32 * (btn_w + gap), btn_y, btn_w, btn_h);
            let enabled = action.enabled();
            let hov = interactive && enabled && r.contains(pointer.x, pointer.y);
            if hov && (pointer.dx != 0.0 || pointer.dy != 0.0 || pointer.left_pressed) {
                self.focus.index = i;
                self.row = None;
            }
            let active = enabled && self.row.is_none() && self.focus.index == i;
            if enabled && is_danger {
                let hov = hov || active;
                let bg = if hov {
                    theme.danger.with_alpha(0.38)
                } else {
                    theme.danger.with_alpha(0.16)
                };
                surface.rect(r.x, r.y, r.w, r.h, bg.to_array(), 8.0);
                surface.outline(
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    theme.danger.to_array(),
                    8.0,
                    if hov { 1.6 } else { 1.0 },
                );
                surface.text(
                    r.x + r.w * 0.5,
                    r.y + r.h * 0.5 - 7.5,
                    label,
                    0.82,
                    theme.text_primary.to_array(),
                    1,
                );
            } else {
                draw_button(surface, r, label, active, hov, enabled, theme);
            }
            if hov && pointer.left_pressed {
                action.activate(out);
            }
        }

        if out.open_game {
            self.open_local_game(live_rows);
            let (game, activity) = game_panels();
            self.draw_game(surface, fonts, pointer, theme, live_rows, game, activity, false,
                MenuKeys::default(), self.row, out);
            return;
        }
        let [left_rect, mid_rect, game_rect, activity] = hub_panels(bar_rect, sh);
        draw_panel_shell(
            surface,
            fonts,
            left_rect,
            "COMMAND CENTER",
            &packs.active_pack().manifest.name,
            theme,
        );

        let lx = left_rect.x + 16.0;
        let lw = left_rect.w - 32.0;
        let mut ly = left_rect.y + 52.0;

        // Live compact telemetry tiles (Vehicle / Radio / Arsenal).
        surface.text(lx, ly, "LIVE SESSION TELEMETRY", 0.72, theme.text_muted.to_array(), 0);
        ly += 18.0;
        let veh_txt = if vehicle.in_vehicle {
            format!(
                "Vehicle: Engine {} | Lights {} | Hazards {}",
                if vehicle.engine_running { "ON" } else { "OFF" },
                match vehicle.headlight_state {
                    1 => "Low",
                    2 => "High",
                    _ => "Off",
                },
                if vehicle.hazards_on { "ON" } else { "OFF" }
            )
        } else {
            "Vehicle: On Foot".to_owned()
        };
        let radio_txt = if radio.radio_on {
            format!("Radio: ON ({} stations, {:.0}% vol)", radio.stations.len(), radio.volume * 100.0)
        } else {
            format!("Radio: OFF ({} unlocked stations)", radio.stations.len())
        };
        let eq_name = weapons
            .weapons
            .iter()
            .find(|w| w.hash == weapons.current_hash)
            .map(|w| w.name.as_str())
            .unwrap_or("Unarmed");
        let wep_txt = format!("Arsenal: {} ({} carried)", eq_name, weapons.weapons.len());

        let tele_r = Rect::new(lx, ly, lw, 78.0);
        surface.rect(tele_r.x, tele_r.y, tele_r.w, tele_r.h, theme.surface_alt.with_alpha(0.72).to_array(), 8.0);
        surface.outline(tele_r.x, tele_r.y, tele_r.w, tele_r.h, theme.surface_border.with_alpha(0.7).to_array(), 8.0, 1.0);
        surface.push_clip(lx + 8.0, ly, lw - 16.0, tele_r.h);
        surface.text(tele_r.x + 12.0, tele_r.y + 10.0, &veh_txt, 0.78, theme.text_primary.to_array(), 0);
        surface.text(tele_r.x + 12.0, tele_r.y + 32.0, &radio_txt, 0.78, theme.text_muted.to_array(), 0);
        surface.text(tele_r.x + 12.0, tele_r.y + 54.0, &wep_txt, 0.78, theme.accent.to_array(), 0);
        surface.pop_clip();
        ly += 94.0;

        surface.text(lx, ly, "VIUI MODULES & STUDIO", 0.72, theme.text_muted.to_array(), 0);
        ly += 20.0;
        let half_l = (lw - 10.0) * 0.5;
        let mod_btns = [
            ("Editor [Shift+F8]", 0),
            ("Vehicle [Shift+F9]", 1),
            ("Radio [F10]", 2),
            ("Wheel [Tab]", 3),
        ];
        for (i, (label, kind)) in mod_btns.into_iter().enumerate() {
            let col = i % 2;
            let row = i / 2;
            let r = Rect::new(
                lx + col as f32 * (half_l + 10.0),
                ly + row as f32 * 46.0,
                half_l,
                38.0,
            );
            let hov = interactive && r.contains(pointer.x, pointer.y);
            let focused = self.row == Some(i);
            draw_button(surface, r, label, false, hov || focused, true, theme);
            if (pointer.left_pressed && hov) || (focused && keys.enter) {
                match kind {
                    0 => out.open_editor = true,
                    1 => out.toggle_vehicle = true,
                    2 => out.toggle_radio = true,
                    _ => out.toggle_weapons = true,
                }
            }
        }

        draw_panel_shell(
            surface,
            fonts,
            mid_rect,
            "UI & THEMES",
            "LIVE",
            theme,
        );

        let rx = mid_rect.x + 16.0;
        let rw = mid_rect.w - 32.0;
        let mut ry = mid_rect.y + 52.0;

        surface.text(rx, ry, "THEME PACKS", 0.72, theme.text_muted.to_array(), 0);
        ry += 20.0;
        let active_idx = packs.active_index();
        let pack_names: Vec<String> = packs
            .packs()
            .iter()
            .take(4)
            .map(|p| p.manifest.name.clone())
            .collect();
        let half_r = (rw - 10.0) * 0.5;
        for (i, name) in pack_names.iter().enumerate() {
            let col = i % 2;
            let row = i / 2;
            let r = Rect::new(
                rx + col as f32 * (half_r + 10.0),
                ry + row as f32 * 40.0,
                half_r,
                33.0,
            );
            let hov = interactive && r.contains(pointer.x, pointer.y);
            let focused = self.row == Some(4 + i);
            draw_button(surface, r, name, i == active_idx, hov || focused, true, theme);
            if focused && (keys.left || keys.right) {
                let n = packs.packs().len();
                let next = (active_idx + if keys.left { n - 1 } else { 1 }) % n;
                out.pack_changed = packs.select_pack(next);
            } else if ((pointer.left_pressed && hov) || (focused && keys.enter)) && packs.select_pack(i) {
                out.pack_changed = true;
            }
        }
        ry += 92.0;

        surface.text(
            rx,
            ry,
            "CUSTOM PC UI REPLACEMENTS",
            0.72,
            theme.text_muted.to_array(),
            0,
        );
        ry += 20.0;
        let hud_label = format!("HUD: {hud_mode_label}");
        let rep_toggles = [
            ("Top-Bar ESC: ON", true, 0),
            (
                if custom_settings_on {
                    "Settings UI: ON"
                } else {
                    "Settings UI: OFF"
                },
                custom_settings_on,
                1,
            ),
            (
                if replace_wheel_on {
                    "Custom Wheel: ON"
                } else {
                    "Custom Wheel: OFF"
                },
                replace_wheel_on,
                2,
            ),
            (hud_label.as_str(), hud_mode_on, 3),
            (
                if custom_saveload_on { "Save/Load UI: ON" } else { "Save/Load UI: OFF" },
                custom_saveload_on,
                4,
            ),
            (if custom_photo_on { "Photo UI: ON" } else { "Photo UI: OFF" }, custom_photo_on, 5),
        ];
        for (i, (label, on, kind)) in rep_toggles.into_iter().enumerate() {
            let (col, row, width) = (i % 2, (i / 2) as f32 * 40.0, (rw - 8.0) / 2.0);
            let r = Rect::new(rx + col as f32 * (width + 8.0), ry + row, width, 34.0);
            let hov = interactive && r.contains(pointer.x, pointer.y);
            let focused = self.row == Some(4 + pack_names.len() + i);
            draw_button(surface, r, label.as_ref(), on, hov || focused, true, theme);
            if (pointer.left_pressed && hov) || (focused && (keys.enter || keys.left || keys.right)) {
                match kind {
                    0 => out.toggle_replace_esc = true,
                    1 => out.toggle_custom_settings = true,
                    2 => out.toggle_replace_wheel = true,
                    3 => out.toggle_modular_hud = true,
                    4 => out.toggle_custom_saveload = true,
                    _ => out.toggle_custom_photo = true,
                }
            }
        }
        ry += 128.0;

        let third_r = (rw - 16.0) / 3.0;

        surface.text(rx, ry, "HUD & NATIVE OVERRIDES", 0.72, theme.text_muted.to_array(), 0);
        ry += 20.0;
        let minimap_vis = packs
            .active_pack()
            .layout
            .find("minimap")
            .map(|e| e.visible)
            .unwrap_or(true);
        let hud_vis = packs
            .active_pack()
            .layout
            .find("hud")
            .map(|e| e.visible)
            .unwrap_or(true);
        let tint_on = packs.active_pack().theme.fwui_tint_enabled;
        let hud_toggles = [
            (if minimap_vis { "Minimap: ON" } else { "Minimap: OFF" }, minimap_vis, 0),
            (if hud_vis { "HUD: ON" } else { "HUD: OFF" }, hud_vis, 1),
            (if tint_on { "Tint: ON" } else { "Tint: OFF" }, tint_on, 2),
        ];
        for (i, (label, on, kind)) in hud_toggles.into_iter().enumerate() {
            let r = Rect::new(rx + i as f32 * (third_r + 8.0), ry, third_r, 34.0);
            let hov = interactive && r.contains(pointer.x, pointer.y);
            let focused = self.row == Some(10 + pack_names.len() + i);
            draw_button(surface, r, label, on, hov || focused, true, theme);
            if (pointer.left_pressed && hov) || (focused && (keys.enter || keys.left || keys.right)) {
                let pack = packs.active_pack_mut();
                match kind {
                    0 => {
                        if let Some(e) = pack.layout.elements.iter_mut().find(|e| e.id == "minimap") {
                            e.visible = !e.visible;
                        }
                    }
                    1 => {
                        if let Some(e) = pack.layout.elements.iter_mut().find(|e| e.id == "hud") {
                            e.visible = !e.visible;
                        }
                    }
                    _ => {
                        pack.theme.fwui_tint_enabled = !pack.theme.fwui_tint_enabled;
                    }
                }
                out.pack_changed = true;
            }
        }

        let game_row = self.row.and_then(|i| i.checked_sub(13 + pack_names.len()));
        self.draw_game(surface, fonts, pointer, theme, live_rows, game_rect, activity, interactive, keys, game_row, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_game(&mut self, surface: &Overlay, fonts: &mut CustomFontCache, pointer: PointerFrame,
        theme: &ResolvedTheme, live_rows: &[PauseRowInfo], game_rect: Rect, activity: Rect,
        interactive: bool, keys: MenuKeys, focus: Option<usize>, out: &mut PauseDashboardOutput,
    ) {
        draw_panel_shell(surface, fonts, game_rect, "GAME & SAVES", "", theme);
        let danger = ResolvedTheme { accent: theme.danger, ..*theme };
        for (i, (label, target)) in CARDS.into_iter().enumerate() {
            let r = Rect::new(game_rect.x + 14.0, game_rect.y + 56.0 + i as f32 * 52.0,
                game_rect.w - 28.0, 42.0);
            let enabled = self.game_enabled(target, live_rows);
            let hover = interactive && enabled && r.contains(pointer.x, pointer.y);
            let new_game = target == PauseNavTarget::NewGame;
            draw_button(surface, r, label, new_game, hover || focus == Some(i), enabled, if new_game { &danger } else { theme });
            if (hover && pointer.left_pressed) || (enabled && focus == Some(i) && keys.enter) {
                out.activate_native = Some(target);
            }
        }

        let mission_rows = &self.activity.actions;
        draw_panel_shell(surface, fonts, activity, "ACTIVITY", self.activity_badge(), theme);
        let area = Rect::new(activity.x + 12.0, activity.y + 56.0, activity.w - 24.0, activity.h - 70.0);
        if !self.activity.is_active() {
            self.activity_scroll = 0.0;
            let lines = crate::custom_help::split_to_width(
                surface,
                "Mission, race, and activity controls appear here automatically.",
                area.w - 20.0,
                0.74,
            );
            let height = 50.0 + lines.len() as f32 * 18.0;
            surface.rect(area.x, area.y, area.w, height, theme.surface_alt.with_alpha(0.65).to_array(), 8.0);
            surface.text(area.x + 10.0, area.y + 12.0, "No active activity", 0.82, theme.text_primary.to_array(), 0);
            for (i, line) in lines.iter().enumerate() {
                surface.text(area.x + 10.0, area.y + 36.0 + i as f32 * 18.0, line,
                    0.74, theme.text_muted.to_array(), 0);
            }
        } else {
            let mut area = area;
            for (text, scale, color, height) in [
                (&self.activity.chapter, 0.74, theme.text_muted, 22.0),
                (&self.activity.title, 0.90, theme.text_primary, 32.0),
            ] {
                if !text.trim().is_empty() {
                    let fitted = crate::custom_help::fit_label(surface, text.trim(), area.w - 8.0, scale);
                    surface.text(area.x + 4.0, area.y, &fitted, scale, color.to_array(), 0);
                    area.y += height;
                    area.h -= height;
                }
            }
            let over = interactive && area.contains(pointer.x, pointer.y);
            let step = ((area.h + 8.0) / mission_rows.len() as f32).clamp(38.0, 50.0);
            let overflow = (step * mission_rows.len() as f32 - 8.0 - area.h).max(0.0);
            if over {
                self.activity_scroll -= pointer.wheel as f32 * step;
            }
            if (keys.up || keys.down) && let Some(i) = focus.and_then(|i| i.checked_sub(CARDS.len())) {
                let y = i as f32 * step;
                self.activity_scroll = self.activity_scroll.min(y).max(y + step - area.h);
            }
            self.activity_scroll = self.activity_scroll.clamp(0.0, overflow);
            surface.push_clip(area.x, area.y, area.w, area.h);
            for (i, mr) in mission_rows.iter().enumerate() {
                let y = area.y + i as f32 * step - self.activity_scroll;
                let r = Rect::new(area.x, y, area.w, step - 8.0);
                let hover = over && r.contains(pointer.x, pointer.y);
                let label = crate::custom_help::fit_label(surface, mr.label.trim(), r.w - 30.0, 0.84);
                let focused = focus == Some(CARDS.len() + i);
                draw_button(surface, r, &label, mr.is_danger, hover || focused, mr.actionable(),
                    if mr.is_danger { &danger } else { theme });
                if mr.actionable() && ((hover && pointer.left_pressed) || (focused && keys.enter)) {
                    out.activate_row = Some(mr.clone());
                }
            }
            surface.pop_clip();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_side_dock(
        &self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        packs: &mut PackManager,
        theme: &ResolvedTheme,
        replace_wheel_on: bool,
        interactive: bool,
        out: &mut PauseDashboardOutput,
    ) {
        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);
        let rect = Self::side_dock_rect(sw, sh);

        let pack_name = packs.active_pack().manifest.name.clone();
        draw_panel_shell(surface, fonts, rect, "VIUI PC DASHBOARD", &pack_name, theme);

        let ix = rect.x + 14.0;
        let iw = rect.w - 28.0;
        let mut cy = rect.y + 48.0;
        let half = (iw - 8.0) * 0.5;

        let module_btns = [
            ("HUD & Theme Editor", 0),
            ("Vehicle Controls", 1),
            ("PC Radio Menu", 2),
            ("Weapon Wheel", 3),
        ];
        for (idx, (label, kind)) in module_btns.into_iter().enumerate() {
            let col = idx % 2;
            let row = idx / 2;
            let r = Rect::new(
                ix + col as f32 * (half + 8.0),
                cy + row as f32 * 36.0,
                half,
                30.0,
            );
            let hov = interactive && r.contains(pointer.x, pointer.y);
            draw_button(surface, r, label, false, hov, true, theme);
            if interactive && pointer.left_pressed && hov {
                match kind {
                    0 => out.open_editor = true,
                    1 => out.toggle_vehicle = true,
                    2 => out.toggle_radio = true,
                    _ => out.toggle_weapons = true,
                }
            }
        }
        cy += 82.0;

        let r_esc = Rect::new(ix, cy, half, 30.0);
        let r_whl = Rect::new(ix + half + 8.0, cy, half, 30.0);
        draw_button(
            surface,
            r_esc,
            "Top-Bar ESC: OFF",
            false,
            interactive && r_esc.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        draw_button(
            surface,
            r_whl,
            if replace_wheel_on {
                "Custom Wheel: ON"
            } else {
                "Custom Wheel: OFF"
            },
            replace_wheel_on,
            interactive && r_whl.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        if interactive && pointer.left_pressed {
            if r_esc.contains(pointer.x, pointer.y) {
                out.toggle_replace_esc = true;
            } else if r_whl.contains(pointer.x, pointer.y) {
                out.toggle_replace_wheel = true;
            }
        }
        cy += 42.0;

        let active_idx = packs.active_index();
        let pack_names: Vec<String> = packs
            .packs()
            .iter()
            .take(4)
            .map(|p| p.manifest.name.clone())
            .collect();
        for (i, name) in pack_names.iter().enumerate() {
            let col = i % 2;
            let row = i / 2;
            let r = Rect::new(
                ix + col as f32 * (half + 8.0),
                cy + row as f32 * 34.0,
                half,
                28.0,
            );
            let hov = interactive && r.contains(pointer.x, pointer.y);
            draw_button(surface, r, name, i == active_idx, hov, true, theme);
            if interactive && pointer.left_pressed && hov && packs.select_pack(i) {
                out.pack_changed = true;
            }
        }
    }
}

fn hub_panels(bar: Rect, sh: f32) -> [Rect; 4] {
    let hub_w = bar.w.min(1440.0);
    let mut x = bar.x + (bar.w - hub_w) * 0.5;
    let y = bar.y + bar.h + 26.0;
    let h = (sh - y - 52.0).clamp(340.0, 420.0);
    let gap = 12.0;
    let usable = hub_w - gap * 3.0;
    [0.31, 0.33, 0.17, 0.19].map(|fraction| {
        let w = usable * fraction;
        let panel = Rect::new(x, y, w, h);
        x += w + gap;
        panel
    })
}

#[test]
fn four_hub_cards_fit_at_720p_and_1080p() {
    for (sw, sh) in [(1280.0_f32, 720.0), (1920.0, 1080.0)] {
        let margin = (sw * 0.035).clamp(20.0, 56.0);
        let bar = Rect::new(margin, 44.0, sw - 2.0 * margin, 62.0);
        let panels = hub_panels(bar, sh);
        assert_eq!(panels.len(), 4);
        let mut edge = margin;
        for panel in panels {
            assert!(panel.x >= edge - 0.001 && panel.w >= 180.0);
            assert!(panel.y >= bar.y + bar.h && panel.h >= 340.0);
            assert!(panel.y + panel.h <= sh - 52.0);
            assert!(panel.x + panel.w <= sw - margin + 0.001);
            edge = panel.x + panel.w + 12.0;
        }
    }
}

#[test]
fn disabled_core_stays_visible_and_rejects_click_and_confirm() {
    let mut photo = crate::fwui_hooks::test_pause_core(0xD59D_F070_770F_1A11);
    photo.provider_available = Some(false);
    let rows = [photo];
    let items = top_items(&rows, false);
    assert_eq!(items.len(), 2);
    assert!(!items[1].1.enabled());
    let mut out = PauseDashboardOutput::default();
    items[1].1.activate(&mut out);
    assert!(out.activate_row.is_none());
    let mut focus = TopFocus { index: 1, held: 0 };
    focus.update(&items, PAD_A, &mut out);
    assert_eq!(focus.index, 0);
    assert!(out.activate_row.is_none() && !out.resume_game);
}

#[test]
fn pause_focus_skips_disabled_rows_in_both_directions() {
    let mut photo = crate::fwui_hooks::test_pause_core(0xD59D_F070_770F_1A11);
    photo.enabled_153 = false;
    let rows = [photo, crate::fwui_hooks::test_pause_core(0x7EA7_5D29_770F_1A11)];
    let items = top_items(&rows, false);
    let mut focus = TopFocus::default();
    let mut out = PauseDashboardOutput::default();
    for button in [PAD_DPAD_RIGHT, PAD_DPAD_LEFT, PAD_DPAD_DOWN, PAD_DPAD_UP] {
        focus.update(&items, button, &mut out);
        let expected = if matches!(button, PAD_DPAD_RIGHT | PAD_DPAD_DOWN) {
            2
        } else {
            0
        };
        assert_eq!(focus.index, expected);
        focus.update(&items, button, &mut out);
        assert_eq!(focus.index, expected);
    }
    focus.update(&items, PAD_DPAD_RIGHT, &mut out);
    focus.update(&items, PAD_A, &mut out);
    assert_eq!(out.activate_row.unwrap().id, rows[1].id);
}

#[test]
fn activity_card_switches_between_freeroam_and_live_actions() {
    let mut dashboard = PauseDashboard::default();
    assert_eq!(dashboard.activity_badge(), "IDLE");
    assert!(dashboard.activity.chapter.is_empty() && dashboard.activity.title.is_empty());
    assert!(dashboard.activity.actions.is_empty());
    let mut row = crate::fwui_hooks::test_pause_core(1);
    row.kind = PauseRowKind::Mission;
    row.label = "Retry".into();
    row.has_accept_behavior = true;
    dashboard.activity.actions.push(row);
    assert_eq!(dashboard.activity_badge(), "LIVE");
    dashboard.activity.actions.clear();
    assert_eq!(dashboard.activity_badge(), "IDLE");
}

#[test]
fn game_top_button_stays_local_and_keyboard_activates_each_card() {
    let rows = [crate::fwui_hooks::test_pause_core(0x2455_B2A6_770F_1A11)];
    let mut dashboard = PauseDashboard::default();
    let mut out = PauseDashboardOutput::default();
    let items = top_items(&rows, false);
    dashboard.focus.cycle(&items, false);
    items[dashboard.focus.index].1.activate(&mut out);
    assert!(out.open_game && out.activate_native.is_none() && out.activate_row.is_none());
    dashboard.open_local_game(&rows);
    assert!(dashboard.local_game);
    for (_, target) in CARDS {
        let mut out = PauseDashboardOutput::default();
        dashboard.game_keys(MenuKeys { enter: true, ..Default::default() }, &rows, &mut out);
        assert_eq!(out.activate_native, Some(target));
        dashboard.game_keys(MenuKeys { down: true, ..Default::default() }, &rows, &mut out);
    }
    assert_eq!(dashboard.row, Some(0));
    assert!(dashboard.leave_game());
    assert!(!dashboard.leave_game());
    assert_eq!(dashboard.row, None);
}

#[test]
fn game_focus_skips_disabled_cards_and_can_activate_a_live_mission() {
    let mut dashboard = PauseDashboard::default();
    let mut mission = crate::fwui_hooks::test_pause_core(5);
    mission.kind = PauseRowKind::Mission;
    mission.label = "Retry".into();
    mission.has_accept_behavior = true;
    dashboard.activity.actions.push(mission);
    let mut disabled = crate::fwui_hooks::test_pause_core(6);
    disabled.kind = PauseRowKind::GameSubdrawer;
    disabled.game_action = Some("save");
    let rows = [disabled];
    dashboard.open_local_game(&rows);
    assert_eq!(dashboard.row, Some(1));
    let mut out = PauseDashboardOutput::default();
    dashboard.game_keys(MenuKeys { up: true, ..Default::default() }, &rows, &mut out);
    dashboard.game_keys(MenuKeys { enter: true, ..Default::default() }, &rows, &mut out);
    assert_eq!(out.activate_row.unwrap().id, 5);
    assert_eq!(out.activate_native, None);
}

#[test]
fn game_card_disables_only_unavailable_targets() {
    let mut dashboard = PauseDashboard::default();
    let mut bytes = [0; 14];
    bytes[7] = 1;
    bytes[8] = 1;
    dashboard.provider = Some(PauseProviderSnapshot {
        app_ptr: 0, controller_ptr: 0, app_vt_rva: 0, controller_vt_rva: 0, bytes,
    });
    assert!(!dashboard.game_enabled(PauseNavTarget::SaveGame, &[]));
    assert!(dashboard.game_enabled(PauseNavTarget::LoadGame, &[]));
    assert!(dashboard.game_enabled(PauseNavTarget::NewGame, &[]));
    let mut load = crate::fwui_hooks::test_pause_core(0x42cb_bd79_770f_1a11);
    load.kind = PauseRowKind::GameSubdrawer;
    load.game_action = Some("load");
    load.event_hash = 0x1;
    load.flow_ctx = 0x10000;
    load.vis_155 = false;
    load.provider_available = Some(true);
    load.accept_stock_gate = Some(false);
    assert!(!dashboard.game_enabled(PauseNavTarget::LoadGame, &[load]));
}
