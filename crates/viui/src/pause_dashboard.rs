//! World-led Pause navigation, local Game and interface drawers, and the Stock UI side dock.

use crate::ui_kit::{
    EditorialGrid, LeftRail, RailState, Scrim, body, disabled, display, draw_directional_scrim,
    draw_shortcut, draw_hairline, draw_left_accent_rail, draw_wayfinding_bar, wash,
};
use pengvin_mod::input::{
    Input, PAD_A, PAD_DPAD_DOWN, PAD_DPAD_LEFT, PAD_DPAD_RIGHT, PAD_DPAD_UP, VK_LSHIFT, VK_RSHIFT, VK_SHIFT,
    VK_TAB,
};
use pengvin_mod::overlay::Overlay;

use crate::fwui_hooks::{
    PauseActivitySnapshot, PauseNavTarget, PauseProviderSnapshot, PauseRowInfo, PauseRowKind,
};
use crate::input::PointerFrame;
use crate::luau_runtime::MenuKeys;
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell};
use crate::theme::{PackManager, ResolvedTheme};

const GAME_ACTIONS: [(&str, PauseNavTarget); 3] = [
    ("Save Game", PauseNavTarget::SaveGame),
    ("Load Game", PauseNavTarget::LoadGame),
    ("New Game", PauseNavTarget::NewGame),
];

#[derive(Clone, Debug, Default)]
pub struct PauseDashboardOutput {
    pub resume_game: bool,
    pub drawer_back: bool,
    open_game: bool,
    open_customize: bool,
    pub open_hotbar: bool,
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

impl PauseDashboardOutput {
    /// Later panels share this frame, including the pointer passed to script hooks.
    pub fn consume_tool_click(&self, pointer: &mut PointerFrame) -> bool {
        if !pointer.left_pressed || !(self.open_editor || self.toggle_vehicle || self.toggle_radio
            || self.open_hotbar || self.toggle_weapons)
        {
            return false;
        }
        pointer.left_pressed = false;
        pointer.left_down = false;
        pointer.left_released = false;
        true
    }
}

enum TopBtn<'a> {
    Resume,
    Customize,
    Native(PauseNavTarget),
    Live(&'a PauseRowInfo),
}

impl TopBtn<'_> {
    fn target(&self) -> Option<PauseNavTarget> {
        match self {
            Self::Native(t) => Some(*t),
            Self::Live(r) => crate::fwui_hooks::core_pause_target(r.id),
            _ => None,
        }
    }

    fn enabled(&self) -> bool {
        !matches!(self, Self::Live(row) if !row.actionable())
    }

    fn activate(&self, out: &mut PauseDashboardOutput) {
        if !self.enabled() {
            return;
        }
        match self {
            Self::Customize => out.open_customize = true,
            Self::Resume => out.resume_game = true,
            Self::Native(PauseNavTarget::Game) => out.open_game = true,
            Self::Live(row) if crate::fwui_hooks::core_pause_target(row.id) == Some(PauseNavTarget::Game) => {
                out.open_game = true
            }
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
            ("Help", PauseNavTarget::Help, false),
            ("Photo", PauseNavTarget::PhotoStudio, false),
            ("Settings", PauseNavTarget::Settings, false),
            ("PengVIn", PauseNavTarget::Pengvin, false),
            ("Exit", PauseNavTarget::ExitGame, true),
        ] {
            items.push((label, TopBtn::Native(target), danger));
        }
    }
    items
}

fn navigation_items(rows: &[PauseRowInfo], preview: bool) -> Vec<TopItem<'_>> {
    let mut items = top_items(rows, preview);
    // Only change presentation order. Each target retains the live row and its gates.
    items[1..].sort_by_key(|(_, button, _)| match button.target() {
        Some(PauseNavTarget::Map) => 0,
        Some(PauseNavTarget::Game) => 1,
        Some(PauseNavTarget::Help) => 2,
        Some(PauseNavTarget::PhotoStudio) => 3,
        Some(PauseNavTarget::Settings) => 4,
        Some(PauseNavTarget::Pengvin) => 5,
        Some(PauseNavTarget::ExitGame) => 7,
        _ => 6,
    });
    items
}

// Only display data survives a native page change. Action pointers and
// eligibility always come from the current frame's validated rows.
#[derive(Debug, PartialEq)]
struct ParentLabel {
    label: String,
    target: Option<PauseNavTarget>,
}

impl ParentLabel {
    fn state(&self) -> RailState {
        if self.target == Some(PauseNavTarget::Game) {
            RailState::Parent
        } else {
            RailState::Subdued
        }
    }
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
            if items[self.index].1.enabled() {
                break;
            }
        }
    }

    fn update(&mut self, items: &[TopItem<'_>], held: u32, keys: MenuKeys, out: &mut PauseDashboardOutput) {
        let pressed = held & !self.held;
        self.held = held;
        // Resume is always present. Drop stale focus without confirming a different action.
        if !items.get(self.index).is_some_and(|item| item.1.enabled()) {
            self.index = 0;
            return;
        }
        let backwards = keys.up || keys.left || keys.tab_prev || pressed & (PAD_DPAD_UP | PAD_DPAD_LEFT) != 0;
        if backwards
            || keys.down
            || keys.right
            || keys.tab_next
            || pressed & (PAD_DPAD_DOWN | PAD_DPAD_RIGHT) != 0
        {
            self.cycle(items, backwards);
        } else if keys.enter || pressed & PAD_A != 0 {
            items[self.index].1.activate(out);
        }
    }
}

fn navigation_buttons(input: Input) -> u32 {
    let mut buttons = input.pad_state(0).map_or(0, |pad| pad.buttons);
    if input.is_key_down(VK_TAB) {
        buttons |=
            if input.is_key_down(VK_SHIFT) || input.is_key_down(VK_LSHIFT) || input.is_key_down(VK_RSHIFT) {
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
    parent_labels: Vec<ParentLabel>,
    local_game: bool,
    customize: bool,
    pack_page: usize,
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

    pub fn new(enabled: bool, replace_stock: bool) -> Self {
        Self {
            enabled,
            replace_stock,
            force_preview: false,
            activity: PauseActivitySnapshot::default(),
            provider: None,
            focus: TopFocus::default(),
            parent_labels: Vec::new(),
            local_game: false,
            customize: false,
            pack_page: 0,
            row: None,
            activity_scroll: 0.0,
        }
    }

    pub fn reset_focus(&mut self) {
        self.parent_labels.clear();
        self.focus = TopFocus::default();
        self.customize = false;
        self.activity_scroll = 0.;
        self.local_game = false;
        self.row = None;
    }

    pub fn leave_game(&mut self) -> bool {
        if !self.local_game && !self.customize {
            return false;
        }
        self.customize = false;
        self.local_game = false;
        self.row = None;
        true
    }

    pub(crate) fn remember_parent(&mut self, rows: &[PauseRowInfo]) {
        let items = navigation_items(rows, self.force_preview);
        if items
            .iter()
            .any(|(_, b, _)| b.target() == Some(PauseNavTarget::Game))
        {
            self.parent_labels = items
                .iter()
                .map(|(label, b, _)| ParentLabel {
                    label: (*label).to_owned(),
                    target: b.target(),
                })
                .collect();
        }
    }

    fn open_local_game(&mut self, rows: &[PauseRowInfo]) {
        self.remember_parent(rows);
        self.local_game = true;
        self.row = None;
        self.game_keys(MenuKeys::default(), rows, &mut PauseDashboardOutput::default());
    }

    fn game_keys(&mut self, keys: MenuKeys, rows: &[PauseRowInfo], out: &mut PauseDashboardOutput) {
        let n = GAME_ACTIONS.len() + self.activity.actions.len();
        let enabled = |i: usize| {
            if i < GAME_ACTIONS.len() {
                self.game_enabled(GAME_ACTIONS[i].1, rows)
            } else {
                self.activity
                    .actions
                    .get(i - GAME_ACTIONS.len())
                    .is_some_and(PauseRowInfo::actionable)
            }
        };
        let old = self.row.filter(|&i| enabled(i));
        let next = if keys.up || keys.down {
            let start = old.unwrap_or(if keys.up { 0 } else { n - 1 });
            (1..=n)
                .map(|d| {
                    if keys.up {
                        (start + n - d) % n
                    } else {
                        (start + d) % n
                    }
                })
                .find(|&i| enabled(i))
        } else {
            old.or_else(|| (0..n).find(|&i| enabled(i)))
        };
        if keys.enter
            && let Some(i) = next
            && (self.row.is_none() || old == next)
        {
            if let Some((_, target)) = GAME_ACTIONS.get(i) {
                out.activate_native = Some(*target);
            } else {
                out.activate_row = Some(self.activity.actions[i - GAME_ACTIONS.len()].clone());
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
        live_rows: &[PauseRowInfo],
        input: Input,
        interactive: bool,
    ) -> PauseDashboardOutput {
        let mut out = PauseDashboardOutput::default();
        if !native_game && !self.is_visible(pause_root_active) {
            return out;
        }

        if self.replace_stock {
            self.render_navigation(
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
                live_rows,
                navigation_buttons(input),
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
    fn render_navigation(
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
        live_rows: &[PauseRowInfo],
        buttons: u32,
        interactive: bool,
        out: &mut PauseDashboardOutput,
    ) {
        let g = PauseLayout::new(surface.width, surface.height);
        let s = g.s;
        let game = native_game || self.local_game;
        let root = !game && !self.customize;
        let edge = if self.customize {
            g.tools
        } else if game {
            g.game
        } else {
            g.rail.bounds
        };
        draw_directional_scrim(
            surface,
            theme,
            Scrim::Pause {
                reading_edge: edge.x + edge.w,
            },
        );
        let mut items = navigation_items(live_rows, self.force_preview);
        let core = items.len();
        items.extend(
            self.activity
                .actions
                .iter()
                .map(|r| (r.label.as_str(), TopBtn::Live(r), r.is_danger)),
        );
        items.push(("Customize Interface", TopBtn::Customize, false));
        let hovered = (0..core).find(|&i| {
            interactive && root && items[i].1.enabled() && g.rail.row(i).contains(pointer.x, pointer.y)
        });
        if interactive && root {
            // A parked pointer cannot override keyboard focus or Enter.
            if (pointer.dx != 0. || pointer.dy != 0. || pointer.left_pressed)
                && let Some(i) = hovered
            {
                self.focus.index = i;
            }
            self.focus.update(&items, buttons, keys, out);
        }
        let customize_index = items.len() - 1;
        if game {
            if self.parent_labels.is_empty() {
                self.remember_parent(live_rows);
            }
            for (i, parent) in self.parent_labels.iter().enumerate() {
                let r = g.rail.row(i);
                g.rail
                    .draw(surface, fonts, theme, r, &parent.label, parent.state(), i == 0);
            }
        } else {
            for (i, (label, btn, danger)) in items[..core].iter().enumerate() {
                let r = g.rail.row(i);
                if btn.target() == Some(PauseNavTarget::ExitGame) {
                    draw_hairline(surface, r.x, r.y - 4. * s, r.w, theme);
                }
                let state = if !root {
                    RailState::Subdued
                } else if !btn.enabled() {
                    RailState::Disabled
                } else if self.focus.index == i {
                    RailState::Focused
                } else {
                    RailState::Idle
                };
                g.rail.draw(surface, fonts, theme, r, label, state, i == 0);
                if *danger && state == RailState::Focused {
                    surface.rect(r.x, r.y, 3. * s, r.h, theme.danger.to_array(), 0.);
                }
                if hovered == Some(i) && pointer.left_pressed {
                    self.focus.index = i;
                    btn.activate(out);
                }
            }
        }
        if game {
            self.game_keys(keys, live_rows, out);
            for (i, (label, target)) in GAME_ACTIONS.iter().enumerate() {
                let r = g.game_row(i);
                let enabled = self.game_enabled(*target, live_rows);
                let hover = interactive && r.contains(pointer.x, pointer.y);
                let state = if !enabled {
                    RailState::Disabled
                } else if self.row == Some(i) {
                    RailState::Focused
                } else {
                    RailState::Idle
                };
                if hover && state == RailState::Idle {
                    draw_wayfinding_bar(surface, r, wash(theme));
                }
                g.rail.draw(surface, fonts, theme, r, label, state, false);
                if let Some(mark) = g.destructive_marker(i) {
                    surface.rect(mark.x, mark.y, mark.w, mark.h, theme.danger.to_array(), 0.);
                }
                if hover && pointer.left_pressed && enabled {
                    self.row = Some(i);
                    out.activate_native = Some(*target);
                }
            }
        }
        if self.activity.is_active() {
            let a = g.activity;
            draw_hairline(surface, a.x, a.y, a.w, theme);
            let chapter = if self.activity.chapter.is_empty() {
                "Active activity"
            } else {
                &self.activity.chapter
            };
            body(
                surface,
                Rect::new(a.x, a.y + 5. * s, a.w, 20. * s),
                chapter,
                12. * s,
                theme.text_muted,
                0,
            );
            let mut y = a.y + 26. * s;
            if !self.activity.title.is_empty() {
                body(
                    surface,
                    Rect::new(a.x, y, a.w, 23. * s),
                    &self.activity.title,
                    16. * s,
                    theme.text_primary,
                    0,
                );
                y += 25. * s;
            }
            let area = Rect::new(a.x, y, a.w, a.y + a.h - y);
            let over = interactive && !self.customize && area.contains(pointer.x, pointer.y);
            let pitch = 32. * s;
            let focus = if game {
                self.row.and_then(|i| i.checked_sub(GAME_ACTIONS.len()))
            } else if root {
                self.focus
                    .index
                    .checked_sub(core)
                    .filter(|i| *i < self.activity.actions.len())
            } else {
                None
            };
            if over {
                self.activity_scroll -= pointer.wheel as f32 * pitch;
            }
            if let Some(i) = focus
                && (keys.up || keys.down || keys.left || keys.right || keys.tab_next || keys.tab_prev)
            {
                let top = i as f32 * pitch;
                self.activity_scroll = self.activity_scroll.min(top).max(top + pitch - area.h);
            }
            self.activity_scroll = self
                .activity_scroll
                .clamp(0., (self.activity.actions.len() as f32 * pitch - area.h).max(0.));
            surface.push_clip(area.x, area.y, area.w, area.h);
            for (i, row) in self.activity.actions.iter().enumerate() {
                let r = Rect::new(area.x, y + i as f32 * pitch - self.activity_scroll, area.w, pitch);
                if r.y + r.h <= area.y || r.y >= area.y + area.h {
                    continue;
                }
                let hover = over && r.contains(pointer.x, pointer.y);
                nav_label(
                    surface,
                    fonts,
                    r,
                    &row.label,
                    24. * s,
                    theme,
                    focus == Some(i),
                    hover,
                    row.actionable(),
                    row.is_danger,
                );
                if hover && row.actionable() && pointer.left_pressed {
                    out.activate_row = Some(row.clone());
                }
            }
            surface.pop_clip();
        } else {
            self.activity_scroll = 0.;
        }
        let hint = g.dismissal;
        surface.rect(
            hint.x - 8. * s, hint.y, hint.w + 16. * s, hint.h,
            theme.surface_bg.with_alpha(0.86).to_array(), 2. * s,
        );
        draw_shortcut(
            surface, hint, s, theme, ("Esc", "", if root { "Resume" } else { "Back" }),
        );
        let footer = if root { g.footer } else { hint };
        let hover = interactive && footer.contains(pointer.x, pointer.y);
        if root {
            let focus = self.focus.index == customize_index;
            if hover || focus {
                draw_wayfinding_bar(surface, footer, wash(theme));
            }
            if focus {
                draw_left_accent_rail(surface, footer, theme);
            }
            body(
                surface,
                Rect::new(footer.x + g.rail.inset(), footer.y, footer.w - 36. * s, footer.h),
                "Customize Interface",
                13. * s,
                if hover || focus {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                0,
            );
            let x = footer.x + footer.w - 16. * s;
            let y = footer.y + footer.h * 0.5;
            for dy in [-5., 5.] {
                surface.line(x - 5. * s, y + dy * s, x, y, theme.text_muted.to_array(), 1.8 * s);
            }
            if hover && pointer.left_pressed {
                out.open_customize = true;
            }
        } else {
            if hover && pointer.left_pressed {
                if native_game {
                    out.drawer_back = true;
                } else {
                    self.leave_game();
                }
            } else if self.customize {
                self.draw_tools(
                    surface,
                    fonts,
                    pointer,
                    packs,
                    theme,
                    keys,
                    interactive,
                    g,
                    custom_settings_on,
                    custom_saveload_on,
                    custom_photo_on,
                    replace_wheel_on,
                    hud_mode_label,
                    out,
                );
            }
        }
        if out.open_game {
            self.open_local_game(live_rows);
        }
        if out.open_customize {
            self.customize = true;
            self.pack_page = packs.active_index() / PACKS_PER_PAGE;
            self.row = Some(packs.active_index());
            self.focus.index = customize_index;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tools(
        &mut self,
        ov: &Overlay,
        fonts: &mut CustomFontCache,
        p: PointerFrame,
        packs: &mut PackManager,
        t: &ResolvedTheme,
        keys: MenuKeys,
        interactive: bool,
        g: PauseLayout,
        settings: bool,
        saves: bool,
        photo: bool,
        wheel: bool,
        hud: &str,
        out: &mut PauseDashboardOutput,
    ) {
        let s = g.s;
        let r = g.tools;
        let count = packs.packs().len();
        let pages = count.div_ceil(PACKS_PER_PAGE);
        let modules = [
            ("HUD Layout Editor", "Shift+F8"),
            ("Vehicle Controls", "Shift+F9"),
            ("Radio", "F10"),
            ("Weapon Hotbar", "Shift+F10"),
        ];
        let mode = |on| if on { "Custom" } else { "Stock UI" };
        let on_off = |on| if on { "On" } else { "Off" };
        let visible = |id: &str| packs.active_pack().layout.find(id).is_none_or(|e| e.visible);
        let toggles = [
            ("Pause", "Stock UI >"),
            ("Settings", mode(settings)),
            ("Wheel", mode(wheel)),
            ("HUD", hud),
            ("Save / Load", mode(saves)),
            ("Photo", mode(photo)),
            ("Minimap", on_off(visible("minimap"))),
            ("HUD layer", on_off(visible("hud"))),
            ("Stock tint", on_off(packs.active_pack().theme.fwui_tint_enabled)),
        ];
        let n = count + modules.len() + toggles.len();
        let mut focus = self.row.unwrap_or(0).min(n - 1);
        if keys.up || keys.down || keys.left || keys.right {
            focus = (focus + if keys.up || keys.left { n - 1 } else { 1 }) % n;
            if focus < count {
                self.pack_page = focus / PACKS_PER_PAGE;
            }
        }
        self.pack_page = self.pack_page.min(pages - 1);
        let section = |fonts: &mut CustomFontCache, label: &str, y: f32| {
            display(
                ov,
                fonts,
                Rect::new(r.x, r.y + y * s, r.w * 0.68, 34. * s),
                label,
                27. * s,
                t.text_primary,
                0,
            );
            draw_hairline(ov, r.x, r.y + (y + 34.) * s, r.w, t);
        };
        section(fonts, "Pack Switcher", 0.);
        section(fonts, "Tools", 186.);
        section(fonts, "UI Replacements", 378.);
        let over = interactive && r.contains(p.x, p.y);
        if pages > 1 {
            let right = r.x + r.w;
            body(
                ov,
                Rect::new(right - 108. * s, r.y, 68. * s, 34. * s),
                &format!("{} / {pages}", self.pack_page + 1),
                12. * s,
                t.text_muted,
                1,
            );
            for (i, label) in ["<", ">"].into_iter().enumerate() {
                let b = Rect::new(
                    right - (if i == 0 { 140. } else { 32. }) * s,
                    r.y,
                    32. * s,
                    34. * s,
                );
                let hover = over && b.contains(p.x, p.y);
                body(
                    ov,
                    b,
                    label,
                    15. * s,
                    if hover { t.accent } else { t.text_primary },
                    1,
                );
                let wheel = over && p.y < r.y + 184. * s && if i == 0 { p.wheel > 0 } else { p.wheel < 0 };
                if hover && p.left_pressed || wheel || (if i == 0 { keys.tab_prev } else { keys.tab_next }) {
                    self.pack_page = (self.pack_page + if i == 0 { pages - 1 } else { 1 }) % pages;
                    focus = self.pack_page * PACKS_PER_PAGE;
                }
            }
        }
        let mut choice = None;
        let start = self.pack_page * PACKS_PER_PAGE;
        for i in (start..(start + PACKS_PER_PAGE).min(count)).chain(count..n) {
            let b = g.tool_row(i, start, count);
            let hover = over && b.contains(p.x, p.y);
            let selected = focus == i;
            if selected || hover {
                draw_wayfinding_bar(ov, b, if selected { t.text_primary } else { wash(t) });
            }
            let ink = if selected {
                t.surface_bg.with_alpha(1.)
            } else {
                t.text_primary
            };
            let offset = 10. * s;
            let mut label = Rect::new(b.x + offset, b.y, b.w - 2.5 * offset, b.h);
            if i < count {
                if i == packs.active_index() {
                    draw_left_accent_rail(ov, b, t);
                }
                body(ov, label, &packs.packs()[i].manifest.name, 13. * s, ink, 0);
            } else {
                let idx = i - count;
                let (name, value) = if idx < modules.len() {
                    modules[idx]
                } else {
                    toggles[idx - modules.len()]
                };
                let value_w = (86. * s).min(label.w * 0.45);
                let value_rect = Rect::new(label.x + label.w - value_w, b.y, value_w, b.h);
                label.w -= value_w + 4. * s;
                body(ov, label, name, 13. * s, ink, 0);
                body(
                    ov,
                    value_rect,
                    value,
                    12. * s,
                    if selected { ink } else { t.text_muted },
                    2,
                );
            }
            if hover && p.left_pressed || selected && keys.enter {
                choice = Some(i);
            }
        }
        self.row = Some(choice.unwrap_or(focus));
        let Some(i) = choice else {
            return;
        };
        if i < count {
            out.pack_changed = packs.select_pack(i);
            if out.pack_changed {
                self.leave_game();
            }
            return;
        }
        match i - count {
            0 => out.open_editor = true,
            1 => out.toggle_vehicle = true,
            2 => out.toggle_radio = true,
            3 => out.open_hotbar = true,
            4 => out.toggle_replace_esc = true,
            5 => out.toggle_custom_settings = true,
            6 => out.toggle_replace_wheel = true,
            7 => out.toggle_modular_hud = true,
            8 => out.toggle_custom_saveload = true,
            9 => out.toggle_custom_photo = true,
            10 | 11 => {
                let id = if i - count == 10 { "minimap" } else { "hud" };
                if let Some(e) = packs
                    .active_pack_mut()
                    .layout
                    .elements
                    .iter_mut()
                    .find(|e| e.id == id)
                {
                    e.visible = !e.visible;
                    out.pack_changed = true;
                }
            }
            _ => {
                let theme = &mut packs.active_pack_mut().theme;
                theme.fwui_tint_enabled = !theme.fwui_tint_enabled;
                out.pack_changed = true;
            }
        }
        if i - count <= 4 {
            self.leave_game();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_side_dock(
        &mut self,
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

        let name = packs.active_pack().manifest.name.replace('—', "–");
        let pack_name = crate::ui_kit::ellipsize(&name, rect.w * 0.43, |s| surface.measure(s, 0.78).0);
        draw_panel_shell(surface, fonts, rect, "VIUI", &pack_name, theme);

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
            let r = Rect::new(ix + col as f32 * (half + 8.0), cy + row as f32 * 36.0, half, 30.0);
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
            "Custom Pause: OFF",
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

        let page_size = 6;
        let pages = packs.packs().len().div_ceil(page_size);
        self.pack_page = self.pack_page.min(pages - 1);
        let page_title = format!("Packs   {} / {pages}", self.pack_page + 1);
        surface.text(ix, cy + 4., &page_title, 0.72, theme.text_muted.to_array(), 0);
        for (i, key) in ["<", ">"].into_iter().enumerate() {
            let r = Rect::new(ix + iw - 70. + i as f32 * 36., cy, 32., 24.);
            let hover = interactive && r.contains(pointer.x, pointer.y);
            draw_button(surface, r, key, false, hover, true, theme);
            let scroll = interactive
                && rect.contains(pointer.x, pointer.y)
                && if i == 0 {
                    pointer.wheel > 0
                } else {
                    pointer.wheel < 0
                };
            if scroll || hover && pointer.left_pressed {
                self.pack_page = (self.pack_page + if i == 0 { pages - 1 } else { 1 }) % pages;
            }
        }
        let start = self.pack_page * page_size;
        for i in start..(start + page_size).min(packs.packs().len()) {
            let j = i - start;
            let r = Rect::new(
                ix + (j % 2) as f32 * (half + 8.),
                cy + 30. + (j / 2) as f32 * 32.,
                half,
                28.,
            );
            let hover = interactive && r.contains(pointer.x, pointer.y);
            let name = crate::ui_kit::ellipsize(&packs.packs()[i].manifest.name, half - 32., |s| {
                surface.measure(s, 0.84).0
            });
            draw_button(surface, r, &name, i == packs.active_index(), hover, true, theme);
            if hover && pointer.left_pressed {
                out.pack_changed = packs.select_pack(i);
            }
        }
    }
}

const PACKS_PER_PAGE: usize = 8;
#[derive(Clone, Copy)]
struct PauseLayout {
    s: f32,
    rail: LeftRail,
    dismissal: Rect,
    game: Rect,
    tools: Rect,
    activity: Rect,
    footer: Rect,
}
impl PauseLayout {
    fn new(w: f32, h: f32) -> Self {
        let g = EditorialGrid::new(w, h);
        let rail = LeftRail::new(g, h);
        let s = rail.scale;
        let x = g.content_x;
        let y = (h - 720. * s) * 0.5;
        let adj = x + rail.bounds.w + 36. * s;
        Self {
            s,
            rail,
            dismissal: g.dismissal(h),
            game: Rect::new(adj, rail.row(2).y, rail.bounds.w, 144. * s),
            tools: Rect::new(adj, y + 50. * s, 460. * s, 600. * s),
            activity: Rect::new(x, y + 500. * s, rail.bounds.w, 128. * s),
            footer: Rect::new(x, y + 650. * s, rail.bounds.w, 36. * s),
        }
    }
    fn game_row(self, i: usize) -> Rect {
        Rect { x: self.game.x, ..self.rail.row(2 + i) }
    }
    fn destructive_marker(self, i: usize) -> Option<Rect> {
        let r = self.game_row(i);
        (GAME_ACTIONS[i].1 == PauseNavTarget::NewGame)
            .then(|| Rect::new(r.x, r.y + 8. * self.s, 3. * self.s, r.h - 16. * self.s))
    }
    fn tool_row(self, i: usize, start: usize, count: usize) -> Rect {
        let r = self.tools;
        let s = self.s;
        if i >= count && i < count + 4 {
            return Rect::new(r.x, r.y + (226. + (i - count) as f32 * 36.) * s, r.w, 34. * s);
        }
        let (j, top) = if i < count {
            (i - start, 40.)
        } else {
            (i - count - 4, 420.)
        };
        let pitch = (r.w + 12. * s) * 0.5;
        Rect::new(
            r.x + (j % 2) as f32 * pitch,
            r.y + (top + (j / 2) as f32 * 35.) * s,
            pitch - 12. * s,
            32. * s,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn nav_label(
    ov: &Overlay,
    fonts: &mut CustomFontCache,
    r: Rect,
    label: &str,
    px: f32,
    t: &ResolvedTheme,
    focus: bool,
    hover: bool,
    enabled: bool,
    danger: bool,
) {
    let c = if !enabled {
        disabled(t)
    } else if focus {
        draw_wayfinding_bar(ov, r, t.text_primary);
        if danger {
            ov.rect(r.x, r.y, 4., r.h, t.danger.to_array(), 0.);
        }
        t.surface_bg.with_alpha(1.)
    } else if hover {
        draw_wayfinding_bar(ov, r, wash(t));
        if danger { t.danger } else { t.text_primary }
    } else {
        t.text_primary
    };
    let inset = r.h * 0.32;
    display(
        ov,
        fonts,
        Rect::new(r.x + inset, r.y, r.w - 2.5 * inset, r.h),
        label,
        px.min(r.h * 0.85),
        c,
        0,
    );
}

#[test]
fn game_drawer_retains_only_parent_labels_and_marks_new_game_at_rest() {
    let mut pause = PauseDashboard::default();
    let mut rows = [
        0x2455_B2A6_770F_1A11,
        0x7EA7_5D29_770F_1A11,
        0x8F20_3E8D_770F_1A11,
        0xD59D_F070_770F_1A11,
        0xB662_FC4E_770F_1A11,
        0x7B7B_872C_770F_1A11,
        0x8065_6909_770F_1A11,
    ]
    .map(crate::fwui_hooks::test_pause_core);
    pause.open_local_game(&rows);
    rows[0].label.clear();
    pause.remember_parent(&[]);
    let labels = pause
        .parent_labels
        .iter()
        .map(|p| p.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        [
            "Resume", "Map", "Game", "Help", "Photo", "Settings", "PengVIn", "Exit"
        ]
    );
    for (i, label) in pause.parent_labels.iter().enumerate() {
        assert_eq!(
            label.state(),
            if i == 2 {
                RailState::Parent
            } else {
                RailState::Subdued
            }
        );
    }
    let g = PauseLayout::new(1280., 720.);
    assert!(g.destructive_marker(0).is_none() && g.destructive_marker(1).is_none());
    let marker = g.destructive_marker(2).unwrap();
    assert!(g.game_row(2).contains(marker.x, marker.y) && marker.h > 0.);
    pause.reset_focus();
    assert!(pause.parent_labels.is_empty());
}

#[test]
fn pause_columns_drawers_and_all_pack_pages_stay_in_bounds() {
    for (w, h) in [(1280., 720.), (1920., 1080.), (2560., 1440.), (3440., 1440.)] {
        let g = PauseLayout::new(w, h);
        let rail = crate::custom_settings::settings_test_rail(w, h);
        assert_eq!(g.rail, rail);
        assert_eq!(g.rail.row(2), rail.row(2));
        assert_eq!(g.game_row(0).y, rail.row(2).y);
        assert_eq!(g.game_row(0).h, rail.row(2).h);
        assert_eq!(g.dismissal.x + g.dismissal.w, w - g.rail.bounds.x);
        assert_eq!(g.dismissal.y, g.footer.y);
        assert_eq!(g.dismissal, EditorialGrid::new(w, h).dismissal(h));
        assert_eq!(g.rail.row(0).h, g.game_row(0).h);
        assert!(g.rail.bounds.x + g.rail.bounds.w < g.game.x && g.rail.bounds.x + g.rail.bounds.w < g.tools.x);
        assert!(g.rail.bounds.y + g.rail.bounds.h < g.activity.y && g.activity.y + g.activity.h < g.footer.y);
        for r in [g.rail.bounds, g.game, g.tools, g.activity, g.footer] {
            assert!(r.x >= 0. && r.y >= 0. && r.x + r.w <= w && r.y + r.h <= h);
        }
        let inside =
            |parent: Rect, r: Rect| parent.contains(r.x, r.y) && parent.contains(r.x + r.w, r.y + r.h);
        for i in 0..8 {
            assert_eq!(g.rail.row(i), rail.row(i));
            assert!(inside(g.rail.bounds, g.rail.row(i)));
        }
        for i in 0..3 {
            assert!(inside(g.game, g.game_row(i)));
        }
        for i in 0..32 {
            assert!(inside(
                g.tools,
                g.tool_row(i, (i / PACKS_PER_PAGE) * PACKS_PER_PAGE, 19)
            ));
        }
    }
}

#[test]
fn pause_routes_game_and_paginated_pack_clicks_without_replaying_enter() {
    let root = std::env::temp_dir().join(format!("viui_pause_tools_{}", std::process::id()));
    let mut packs = PackManager::new(root);
    for extra in ["b-pack", "c-pack", "d-pack", "z-extra"] {
        packs.export_active_as(extra, extra).unwrap();
    }
    let index = packs
        .packs()
        .iter()
        .position(|p| p.manifest.id == "editorial")
        .unwrap();
    assert!(packs.select_pack(index));
    let g = PauseLayout::new(1280., 720.);
    let mut pause = PauseDashboard::default();
    pause.force_preview = true;
    let ov = crate::svg_atlas::tests::test_overlay();
    let mut fonts = CustomFontCache::default();
    let click = |r: Rect| PointerFrame {
        x: r.x + r.w * 0.5,
        y: r.y + r.h * 0.5,
        left_pressed: true,
        ..Default::default()
    };
    let mut draw = |p: &mut PauseDashboard, keys, pointer| {
        let mut out = PauseDashboardOutput::default();
        let theme = packs.active_pack().theme.resolve();
        p.render_navigation(
            keys,
            false,
            &ov,
            &mut fonts,
            pointer,
            &mut packs,
            &theme,
            true,
            true,
            true,
            true,
            "Stock",
            &[],
            0,
            true,
            &mut out,
        );
        out
    };
    let result = draw(&mut pause, MenuKeys::default(), click(g.rail.row(2)));
    assert!(pause.local_game && result.activate_native.is_none());
    let result = draw(&mut pause, MenuKeys::default(), click(g.game_row(1)));
    assert_eq!(result.activate_native, Some(PauseNavTarget::LoadGame));
    draw(&mut pause, MenuKeys::default(), click(g.footer));
    assert!(pause.local_game);
    draw(&mut pause, MenuKeys::default(), click(g.dismissal));
    assert!(!pause.local_game);
    draw(&mut pause, MenuKeys::default(), click(g.footer));
    assert!(pause.customize);
    let next = MenuKeys {
        tab_next: true,
        ..Default::default()
    };
    draw(&mut pause, next, PointerFrame::default());
    assert_eq!(pause.pack_page, 1);
    let result = draw(&mut pause, MenuKeys::default(), click(g.tool_row(8, 8, 9)));
    assert!(result.pack_changed && !pause.customize);
    assert_eq!(packs.active_pack().manifest.id, "z-extra");
}

#[test]
fn opening_radio_consumes_the_tool_click_before_station_selection() {
    use crate::radio_panel::RadioPanel;
    use crate::state::{RadioCommand, RadioSnapshot, RadioStationEntry};
    use crate::svg_atlas::SvgAtlasCache;

    let root = std::env::temp_dir().join(format!("viui_pause_radio_{}", std::process::id()));
    let mut panel = RadioPanel::new(&root);
    let mut packs = PackManager::new(root);
    let theme = packs.active_pack().theme.resolve();
    let ov = crate::svg_atlas::tests::test_overlay();
    let mut fonts = CustomFontCache::default();
    let mut atlas = SvgAtlasCache::default();
    let g = PauseLayout::new(ov.width, ov.height);
    let count = packs.packs().len();
    let tool = g.tool_row(count + 2, 0, count);
    let click = PointerFrame {
        x: tool.x + tool.w * 0.5,
        y: tool.y + tool.h * 0.5,
        left_pressed: true,
        left_down: true,
        ..Default::default()
    };
    let mut out = PauseDashboardOutput::default();
    PauseDashboard::default().draw_tools(
        &ov, &mut fonts, click, &mut packs, &theme, MenuKeys::default(), true, g,
        true, true, true, true, "Stock", &mut out,
    );
    assert!(out.toggle_radio);
    let mut pointer = click;
    assert!(out.consume_tool_click(&mut pointer));
    assert!(!pointer.left_pressed && !pointer.left_down);
    assert!(panel.toggle());
    let radio = RadioSnapshot {
        radio_on: true,
        stations: (0..12).map(|index| RadioStationEntry {
            index, hash: index as u32 + 1, name: format!("Station {index}"),
        }).collect(),
        ..Default::default()
    };
    let mut render = |p| panel.render_and_interact(
        MenuKeys::default(), &ov, &mut fonts, &mut atlas, p, &packs.active_pack().layout,
        &theme, &radio, &radio.stock_spectrum(), true,
    );
    assert!(render(pointer).is_none());
    // A subsequent deliberate click at that same position really does hit a station.
    assert!(matches!(render(click), Some(RadioCommand::TuneStation { .. })));
}

#[test]
fn customize_back_closes_only_the_local_drawer() {
    let mut pause = PauseDashboard::default();
    pause.customize = true;
    pause.row = Some(7);
    assert!(pause.leave_game());
    assert!(!pause.customize && pause.row.is_none() && !pause.leave_game());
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
    focus.update(&items, PAD_A, MenuKeys::default(), &mut out);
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
        focus.update(&items, button, MenuKeys::default(), &mut out);
        let expected = if matches!(button, PAD_DPAD_RIGHT | PAD_DPAD_DOWN) {
            2
        } else {
            0
        };
        assert_eq!(focus.index, expected);
        focus.update(&items, button, MenuKeys::default(), &mut out);
        assert_eq!(focus.index, expected);
    }
    focus.update(&items, PAD_DPAD_RIGHT, MenuKeys::default(), &mut out);
    focus.update(&items, PAD_A, MenuKeys::default(), &mut out);
    assert_eq!(out.activate_row.unwrap().id, rows[1].id);
}

#[test]
fn activity_only_appears_with_live_actions() {
    let mut dashboard = PauseDashboard::default();
    assert!(!dashboard.activity.is_active());
    assert!(dashboard.activity.chapter.is_empty() && dashboard.activity.title.is_empty());
    assert!(dashboard.activity.actions.is_empty());
    let mut row = crate::fwui_hooks::test_pause_core(1);
    row.kind = PauseRowKind::Mission;
    row.label = "Retry".into();
    row.has_accept_behavior = true;
    dashboard.activity.actions.push(row);
    assert!(dashboard.activity.is_active());
    dashboard.activity.actions.clear();
    assert!(!dashboard.activity.is_active());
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
    for (_, target) in GAME_ACTIONS {
        let mut out = PauseDashboardOutput::default();
        dashboard.game_keys(
            MenuKeys {
                enter: true,
                ..Default::default()
            },
            &rows,
            &mut out,
        );
        assert_eq!(out.activate_native, Some(target));
        dashboard.game_keys(
            MenuKeys {
                down: true,
                ..Default::default()
            },
            &rows,
            &mut out,
        );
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
    dashboard.game_keys(
        MenuKeys {
            up: true,
            ..Default::default()
        },
        &rows,
        &mut out,
    );
    dashboard.game_keys(
        MenuKeys {
            enter: true,
            ..Default::default()
        },
        &rows,
        &mut out,
    );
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
        app_ptr: 0,
        controller_ptr: 0,
        app_vt_rva: 0,
        controller_vt_rva: 0,
        bytes,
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
