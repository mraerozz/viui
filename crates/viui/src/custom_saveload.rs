//! Built-in Save/Load renderer for packs without a scripted replacement.
use crate::fwui_hooks::{SaveLoadSlotSnapshot, SaveLoadSnapshot};
use crate::input::PointerFrame;
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell};
use crate::theme::ResolvedTheme;
use pengvin_mod::overlay::Overlay;

#[derive(Default, Debug, PartialEq, Eq)]
pub enum SaveLoadUiAction {
    #[default]
    None,
    Back,
    SelectSlot(u32),
    ConfirmPrimary(u32),
    DeleteSelected(u32),
    ToggleCustom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveLoadConfirmKind {
    Overwrite,
    Load,
    Delete,
}

#[derive(Default)]
pub struct CustomSaveLoadOutput {
    pub action: SaveLoadUiAction,
    pub hovered: bool,
}

pub struct CustomSaveLoadMenu {
    pub enabled: bool,
    confirm: Option<(SaveLoadConfirmKind, u64, u32)>,
    confirm_rendered: bool,
    first: usize,
    detail_offset: usize,
    selection: Option<(u64, u32)>,
}

impl Default for CustomSaveLoadMenu {
    fn default() -> Self {
        Self {
            enabled: true,
            confirm: None,
            confirm_rendered: false,
            first: 0,
            detail_offset: 0,
            selection: None,
        }
    }
}

fn heading(page: &SaveLoadSnapshot) -> &'static str {
    match (page.vm_attached, page.mode) {
        (true, "save") => "SAVE GAME",
        (true, "load") => "LOAD GAME",
        _ => "LOADING...",
    }
}

fn selected(page: &SaveLoadSnapshot) -> Option<&SaveLoadSlotSnapshot> {
    if !page.vm_attached {
        return None;
    }
    page.slots.get(page.selected_index.checked_sub(1)? as usize)
}

fn wrapped(
    surface: &Overlay,
    text: &str,
    rect: Rect,
    theme: &ResolvedTheme,
    offset: usize,
) -> usize {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let prev = line.len();
            if prev > 0 {
                line.push(' ');
            }
            line.push_str(word);
            if prev > 0 && surface.measure(&line, 0.84).0 > rect.w {
                line.truncate(prev);
                lines.push(line);
                line = word.to_owned();
            }
        }
        lines.push(line);
    }
    let count = (rect.h / 22.0) as usize;
    let first = offset.min(lines.len().saturating_sub(count));
    for (i, line) in lines.iter().skip(first).take(count).enumerate() {
        surface.text(
            rect.x,
            rect.y + i as f32 * 22.0,
            line,
            0.84,
            theme.text_muted.to_array(),
            0,
        );
    }
    first
}

impl CustomSaveLoadMenu {
    pub fn stock_pill_rect(sw: f32) -> Rect {
        Rect::new((sw - 196.0).max(16.0), 14.0, 182.0, 32.0)
    }
    pub fn render_stock_pill(
        surface: &Overlay,
        p: PointerFrame,
        t: &ResolvedTheme,
    ) -> CustomSaveLoadOutput {
        let r = Self::stock_pill_rect(surface.width);
        let hovered = r.contains(p.x, p.y);
        draw_button(surface, r, "VIUI Save/Load", true, hovered, true, t);
        CustomSaveLoadOutput {
            hovered,
            action: if hovered && p.left_pressed {
                SaveLoadUiAction::ToggleCustom
            } else {
                SaveLoadUiAction::None
            },
        }
    }
    pub fn has_confirm(&self) -> bool {
        self.confirm.is_some()
    }
    pub fn clear_confirm(&mut self) {
        self.confirm = None;
        self.confirm_rendered = false;
    }

    pub fn open_delete_confirm_for_slot(&mut self, page: &SaveLoadSnapshot, physical_slot: u32) -> bool {
        if self.has_confirm() || !page.vm_attached || !page.ready
            || !page.slots.iter().any(|r| r.physical_slot == physical_slot && r.can_delete)
        {
            return false;
        }
        self.confirm = Some((SaveLoadConfirmKind::Delete, page.generation, physical_slot));
        self.confirm_rendered = false;
        true
    }

    fn confirm_row<'a>(&self, page: &'a SaveLoadSnapshot) -> Option<&'a SaveLoadSlotSnapshot> {
        let (kind, generation, slot) = self.confirm?;
        if !page.vm_attached || !page.ready || generation != page.generation {
            return None;
        }
        if kind == SaveLoadConfirmKind::Delete {
            return page.slots.iter().find(|r| r.physical_slot == slot && r.can_delete);
        }
        selected(page).filter(|r| r.physical_slot == slot)
    }

    pub fn open_confirm(&mut self, page: &SaveLoadSnapshot, delete: bool) -> SaveLoadUiAction {
        use SaveLoadConfirmKind::*;
        let Some(row) = selected(page) else {
            return SaveLoadUiAction::None;
        };
        if self.has_confirm() || !page.ready {
            return SaveLoadUiAction::None;
        }
        if delete {
            self.open_delete_confirm_for_slot(page, row.physical_slot);
            return SaveLoadUiAction::None;
        }
        let kind = match row.action {
            "save" if row.can_action => {
                return SaveLoadUiAction::ConfirmPrimary(row.physical_slot);
            }
            "overwrite" if row.can_action => Overwrite,
            "load" if row.can_action => Load,
            _ => return SaveLoadUiAction::None,
        };
        self.confirm = Some((kind, page.generation, row.physical_slot));
        SaveLoadUiAction::None
    }

    pub fn accept_confirm(&mut self, page: &SaveLoadSnapshot) -> SaveLoadUiAction {
        use SaveLoadConfirmKind::*;
        let Some((kind, _, slot)) = self.confirm else {
            return SaveLoadUiAction::None;
        };
        let row = self.confirm_row(page);
        // Reject Enter or clicks that predate the first frame of the host dialog.
        if row.is_some() && kind == Delete && !self.confirm_rendered {
            return SaveLoadUiAction::None;
        }
        self.clear_confirm();
        let Some(row) = row else { return SaveLoadUiAction::None };
        match kind {
            Delete if row.can_delete => SaveLoadUiAction::DeleteSelected(slot),
            Overwrite if row.can_action && row.action == "overwrite" => {
                SaveLoadUiAction::ConfirmPrimary(slot)
            }
            Load if row.can_action && row.action == "load" => {
                SaveLoadUiAction::ConfirmPrimary(slot)
            }
            _ => SaveLoadUiAction::None,
        }
    }

    pub fn render_and_interact(
        &mut self,
        s: &Overlay,
        fonts: &mut CustomFontCache,
        p: PointerFrame,
        t: &ResolvedTheme,
        page: &SaveLoadSnapshot,
    ) -> CustomSaveLoadOutput {
        use SaveLoadUiAction::*;
        let mut out = CustomSaveLoadOutput::default();
        let (sw, sh) = (s.width, s.height);
        let w = (sw * 0.93).min(1380.0);
        let x = (sw - w) * 0.5;
        let y = 96.0;
        let h = sh - y - 32.0;
        let row = selected(page);
        if self.has_confirm() && self.confirm_row(page).is_none() {
            self.clear_confirm();
        }
        let modal = self.has_confirm();
        let mut button =
            |r: Rect, label: &str, active: bool, enabled: bool, theme: &ResolvedTheme| {
                let hover = !modal && enabled && r.contains(p.x, p.y);
                out.hovered |= hover;
                draw_button(s, r, label, active, hover, enabled, theme);
                hover && p.left_pressed
            };
        s.rect(0.0, 0.0, sw, sh, [0.018, 0.022, 0.034, 1.0], 0.0);
        s.rect(x, 24.0, w, 56.0, t.surface_bg.to_array(), t.corner_radius);
        fonts.draw_heading(s, x + 18.0, 40.0, heading(page), 22.0, t.text_primary);
        if button(
            Rect::new(x + w - 308.0, 35.0, 174.0, 34.0),
            "Stock Save/Load",
            false,
            true,
            t,
        ) {
            out.action = ToggleCustom;
        }
        if button(
            Rect::new(x + w - 124.0, 35.0, 112.0, 34.0),
            "Back  Esc",
            false,
            true,
            t,
        ) {
            out.action = Back;
        }
        if !page.vm_attached {
            s.text(
                sw * 0.5,
                sh * 0.5,
                "Reading save slots...",
                1.0,
                t.text_muted.to_array(),
                1,
            );
            return out;
        }
        let left = Rect::new(x, y, (w - 16.0) * 0.48, h);
        let right = Rect::new(x + left.w + 16.0, y, w - left.w - 16.0, h);
        draw_panel_shell(
            s,
            fonts,
            left,
            "SAVE SLOTS",
            &page.slots.len().to_string(),
            t,
        );
        draw_panel_shell(
            s,
            fonts,
            right,
            "SLOT DETAILS",
            if page.ready { "" } else { "BUSY..." },
            t,
        );
        let visible = (((h - 60.0) / 40.0).floor() as usize).max(1);
        let key = Some((page.generation, page.selected_index));
        if self.selection != key {
            let idx = page.selected_index.saturating_sub(1) as usize;
            self.first = self.first.clamp((idx + 1).saturating_sub(visible), idx);
            self.selection = key;
            self.detail_offset = 0;
        }
        if !modal && left.contains(p.x, p.y) {
            self.first = self.first.saturating_add_signed(-p.wheel.signum() as isize);
        }
        self.first = self.first.min(page.slots.len().saturating_sub(visible));
        for (i, item) in page.slots.iter().skip(self.first).take(visible).enumerate() {
            let r = Rect::new(
                left.x + 12.0,
                y + 50.0 + i as f32 * 40.0,
                left.w - 24.0,
                35.0,
            );
            let name = if item.title.is_empty() {
                if item.action == "save" {
                    "Empty slot"
                } else {
                    "—"
                }
            } else {
                &item.title
            };
            let label = format!("{:02}   {name}   {} {}", item.index, item.date, item.time);
            s.push_clip(r.x, r.y, r.w, r.h);
            if button(r, &label, item.index == page.selected_index, true, t) {
                out.action = SelectSlot(item.index - 1);
            }
            s.pop_clip();
        }
        let dx = right.x + 18.0;
        let dw = right.w - 36.0;
        if let Some(item) = row {
            s.push_clip(dx, y + 48.0, dw, (h - 118.0).max(0.0));
            fonts.draw_heading(s, dx, y + 60.0, &item.title, 20.0, t.text_primary);
            s.text(
                dx,
                y + 96.0,
                &format!("{}  {}", item.date, item.time),
                0.84,
                t.text_muted.to_array(),
                0,
            );
            s.text(
                dx,
                y + 132.0,
                &item.mission_title,
                0.94,
                t.accent.to_array(),
                0,
            );
            if !modal && right.contains(p.x, p.y) {
                self.detail_offset = self
                    .detail_offset
                    .saturating_add_signed(-p.wheel.signum() as isize);
            }
            self.detail_offset = wrapped(
                s,
                &item.description,
                Rect::new(dx, y + 166.0, dw, h - 240.0),
                t,
                self.detail_offset,
            );
            s.pop_clip();
            let danger = ResolvedTheme {
                accent: t.danger,
                ..*t
            };
            let label = match item.action {
                "overwrite" => "OVERWRITE",
                "load" => "LOAD",
                "save" => "SAVE",
                _ => "UNAVAILABLE",
            };
            let bw = if item.can_delete {
                (dw - 12.0) * 0.5
            } else {
                dw
            };
            let by = y + h - 56.0;
            if button(
                Rect::new(dx, by, bw, 40.0),
                label,
                true,
                page.ready && item.can_action,
                t,
            ) {
                out.action = self.open_confirm(page, false);
            }
            if item.can_delete
                && button(
                    Rect::new(dx + bw + 12.0, by, bw, 40.0),
                    "DELETE",
                    true,
                    page.ready,
                    &danger,
                )
            {
                out.action = self.open_confirm(page, true);
            }
        } else {
            s.text(
                dx,
                y + 62.0,
                if page.slots.is_empty() {
                    "No save slots available"
                } else {
                    "Select a slot"
                },
                0.9,
                t.text_muted.to_array(),
                0,
            );
        }
        if modal {
            return self.render_confirm(s, fonts, p, t, page);
        }
        out
    }

    pub fn render_confirm(
        &mut self,
        s: &Overlay,
        fonts: &mut CustomFontCache,
        p: PointerFrame,
        t: &ResolvedTheme,
        page: &SaveLoadSnapshot,
    ) -> CustomSaveLoadOutput {
        let mut out = CustomSaveLoadOutput::default();
        let (Some((kind, ..)), Some(item)) = (self.confirm, self.confirm_row(page)) else {
            self.clear_confirm();
            return out;
        };
        let danger = ResolvedTheme { accent: t.danger, ..*t };
        let (sw, sh) = (s.width, s.height);
        let title = match kind {
            SaveLoadConfirmKind::Delete => "DELETE SAVE?",
            SaveLoadConfirmKind::Overwrite => "OVERWRITE SAVE?",
            SaveLoadConfirmKind::Load => "LOAD GAME?",
        };
        s.rect(0.0, 0.0, sw, sh, [0.0, 0.0, 0.0, 0.72], 0.0);
        let mw = (sw * 0.93).min(480.0);
        let m = Rect::new((sw - mw) * 0.5, (sh - 176.0) * 0.5, mw, 176.0);
        draw_panel_shell(s, fonts, m, title, "", t);
        s.push_clip(m.x + 16.0, m.y + 48.0, m.w - 32.0, 60.0);
        wrapped(
            s,
            &format!("Slot {}   {}", item.index, item.title),
            Rect::new(m.x + 16.0, m.y + 58.0, m.w - 32.0, 48.0),
            t,
            0,
        );
        s.pop_clip();
        let accept = if kind == SaveLoadConfirmKind::Delete { "Delete  Enter" } else { "Confirm  Enter" };
        for (i, label) in ["Cancel  Esc", accept].into_iter().enumerate() {
            let r = Rect::new(
                m.x + 16.0 + i as f32 * (mw * 0.5 - 10.0),
                m.y + 120.0,
                mw * 0.5 - 22.0,
                40.0,
            );
            let hover = r.contains(p.x, p.y);
            out.hovered |= hover;
            draw_button(
                s,
                r,
                label,
                i == 1,
                hover,
                true,
                if i == 1 && kind != SaveLoadConfirmKind::Load {
                    &danger
                } else {
                    t
                },
            );
            if hover && p.left_pressed {
                if i == 0 {
                    self.clear_confirm();
                } else {
                    out.action = self.accept_confirm(page);
                }
            }
        }
        self.confirm_rendered = self.has_confirm();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_until_attached() {
        let mut page = SaveLoadSnapshot {
            active: true,
            mode: "save",
            ..Default::default()
        };
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut menu = CustomSaveLoadMenu::default();
        for mode in ["save", "load"] {
            page.mode = mode;
            assert_eq!(heading(&page), "LOADING...");
            assert!(selected(&page).is_none());
            let output = menu.render_and_interact(
                &surface,
                &mut CustomFontCache::default(),
                PointerFrame {
                    x: 760.0,
                    y: 650.0,
                    left_pressed: true,
                    ..Default::default()
                },
                &crate::theme::ThemePack::default().resolve(),
                &page,
            );
            assert_eq!(output.action, SaveLoadUiAction::None);
        }
        page.vm_attached = true;
        assert_eq!(heading(&page), "LOAD GAME");
    }
    #[test]
    fn cancel_delete_leaves_no_queued_action_or_parent_cancel() {
        let mut menu = CustomSaveLoadMenu::default();
        let page = SaveLoadSnapshot {
            ready: true, active: true, vm_attached: true, selected_index: 1, slot_count: 1,
            slots: vec![SaveLoadSlotSnapshot { can_delete: true, ..Default::default() }],
            ..Default::default()
        };
        let mut drawer = crate::PauseDrawer::default();
        let covered = drawer.reconcile(crate::PauseDrawerObservation::Covered, true, std::time::Instant::now());
        assert_eq!(menu.open_confirm(&page, true), SaveLoadUiAction::None);
        assert!(menu.has_confirm());
        let cancel = menu.render_and_interact(
            &crate::svg_atlas::tests::test_overlay(),
            &mut CustomFontCache::default(),
            PointerFrame { x: 500., y: 410., left_pressed: true, ..Default::default() },
            &crate::theme::ThemePack::default().resolve(),
            &page,
        );
        assert_eq!(cancel.action, SaveLoadUiAction::None);
        assert!(!menu.has_confirm());
        assert!(crate::queued_saveload_action(menu.accept_confirm(&page)).is_none());
        assert!(covered.owned && covered.yielding);
        assert_eq!(drawer.pending, crate::DrawerPending::None);
    }

    #[test]
    fn actions_require_matching_confirmation() {
        use SaveLoadUiAction::*;
        let mut menu = CustomSaveLoadMenu::default();
        let mut page = SaveLoadSnapshot {
            active: true,
            vm_attached: true,
            ready: true,
            selected_index: 1,
            slots: vec![SaveLoadSlotSnapshot {
                physical_slot: 7,
                action: "save",
                can_action: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(menu.open_confirm(&page, false), ConfirmPrimary(7));
        assert_eq!(menu.open_confirm(&page, true), None);
        assert!(!menu.has_confirm());
        page.slots[0].can_delete = true;
        for (action, delete, result) in [
            ("overwrite", false, ConfirmPrimary(7)),
            ("load", false, ConfirmPrimary(7)),
            ("load", true, DeleteSelected(7)),
        ] {
            page.slots[0].action = action;
            assert_eq!(menu.open_confirm(&page, delete), None);
            assert!(menu.has_confirm());
            menu.clear_confirm();
            assert_eq!(menu.accept_confirm(&page), None);
            menu.open_confirm(&page, delete);
            if delete {
                assert_eq!(menu.accept_confirm(&page), None);
                assert!(menu.has_confirm());
                menu.render_confirm(
                    &crate::svg_atlas::tests::test_overlay(),
                    &mut CustomFontCache::default(),
                    PointerFrame::default(),
                    &crate::theme::ThemePack::default().resolve(),
                    &page,
                );
            }
            assert_eq!(menu.accept_confirm(&page), result);
            assert!(!menu.has_confirm());
        }
        menu.open_confirm(&page, true);
        page.generation += 1;
        assert_eq!(menu.accept_confirm(&page), None);
    }
    #[test]
    fn modal_blocks_slot_toggle_and_back_clicks() {
        use SaveLoadUiAction::*;
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut menu = CustomSaveLoadMenu::default();
        let page = SaveLoadSnapshot {
            active: true,
            vm_attached: true,
            ready: true,
            mode: "load",
            selected_index: 1,
            slot_count: 2,
            slots: (1..=2)
                .map(|index| SaveLoadSlotSnapshot {
                    index,
                    physical_slot: 12 - index,
                    action: "load",
                    can_action: true,
                    can_delete: true,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut click = |x, y| {
            menu.render_and_interact(
                &surface,
                &mut CustomFontCache::default(),
                PointerFrame {
                    x,
                    y,
                    left_pressed: true,
                    ..Default::default()
                },
                &crate::theme::ThemePack::default().resolve(),
                &page,
            )
            .action
        };
        assert_eq!(click(750., 650.), None);
        for (x, y) in [(200., 200.), (1000., 50.), (1150., 50.), (1050., 650.)] {
            assert_eq!(click(x, y), None);
        }
        assert_eq!(click(750., 410.), ConfirmPrimary(11));
        assert_eq!(click(1050., 650.), None);
        assert_eq!(click(500., 410.), None);
        assert_eq!(click(200., 200.), SelectSlot(1));
        assert_eq!(click(1000., 50.), ToggleCustom);
        assert_eq!(click(1150., 50.), Back);
    }

    #[test]
    fn pill_fits_top_right() {
        let r = CustomSaveLoadMenu::stock_pill_rect(1280.0);
        assert_eq!((r.x, r.y, r.w, r.h), (1084.0, 14.0, 182.0, 32.0));
        assert!(r.x + r.w <= 1280.0 - 14.0 && r.y + r.h < 720.0);
    }
}
