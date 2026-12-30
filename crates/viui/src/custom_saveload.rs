//! Built-in Save/Load renderer for packs without a scripted replacement.
use crate::fwui_hooks::{SaveLoadSlotSnapshot, SaveLoadSnapshot};
use crate::input::PointerFrame;
use crate::render::{CustomFontCache, Rect, draw_button};
use crate::theme::ResolvedTheme;
use crate::ui_kit::{
    BONE, EditorialGrid, Scrim, body, display, draw_directional_scrim, draw_footer_legend,
    draw_hairline, draw_setting_row, draw_shortcut, draw_wayfinding_bar, wash,
};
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
    let sc = EditorialGrid::new(surface.width, surface.height).scale;
    let body_px = 14.5 * sc;
    let meas_scale = crate::ui_kit::body_scale(surface, body_px);
    let line_h = 24.0 * sc;
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let prev = line.len();
            if prev > 0 {
                line.push(' ');
            }
            line.push_str(word);
            if prev > 0 && surface.measure(&line, meas_scale).0 > rect.w {
                line.truncate(prev);
                lines.push(line);
                line = word.to_owned();
            }
        }
        lines.push(line);
    }
    let count = (rect.h / line_h) as usize;
    let first = offset.min(lines.len().saturating_sub(count));
    for (i, line) in lines.iter().skip(first).take(count).enumerate() {
        body(
            surface,
            Rect::new(rect.x, rect.y + i as f32 * line_h, rect.w, line_h),
            line,
            body_px,
            theme.text_muted,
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
        let grid = EditorialGrid::new(sw, sh);
        let sc = grid.scale;
        let row = selected(page);
        if self.has_confirm() && self.confirm_row(page).is_none() {
            self.clear_confirm();
        }
        let modal = self.has_confirm();
        let over = |r: Rect| r.contains(p.x, p.y);
        let click = |r: Rect| !modal && over(r) && p.left_pressed;

        draw_directional_scrim(s, t, Scrim::Settings);
        let header_y = ((sh - 720. * sc) * 0.5 + 40. * sc).round();
        let content_top = header_y + 64. * sc;
        let footer = grid.footer(sh);
        let hint = grid.dismissal(sh);
        let content_h = (footer.y - content_top - 26. * sc).max(120. * sc);

        display(
            s,
            fonts,
            Rect::new(grid.content_x, header_y, 340. * sc, 42. * sc),
            heading(page),
            34. * sc,
            t.text_primary,
            0,
        );
        let stock_r = Rect::new(grid.content_x + grid.content_w - 130. * sc, header_y + 4. * sc, 130. * sc, 34. * sc);
        if over(stock_r) && !modal {
            out.hovered = true;
            draw_wayfinding_bar(s, stock_r, wash(t));
        }
        body(s, stock_r, "Stock UI", 14. * sc, if over(stock_r) { t.text_primary } else { t.text_muted }, 1);
        if click(stock_r) {
            out.action = ToggleCustom;
        }
        draw_hairline(s, grid.content_x, header_y + 46. * sc, grid.content_w, t);

        if !page.vm_attached {
            body(
                s,
                Rect::new(grid.content_x, content_top, grid.content_w, content_h),
                "Reading save slots...",
                15. * sc,
                t.text_muted,
                1,
            );
            draw_footer_legend(s, Rect { w: hint.x - footer.x, ..footer }, sc, t, [("", "", "")]);
            draw_hairline(s, hint.x, hint.y - 7. * sc, hint.w, t);
            draw_shortcut(s, hint, sc, t, ("Esc", "", "Back"));
            return out;
        }

        let left_w = (grid.content_w * 0.56).min(640. * sc);
        let list = Rect::new(grid.content_x, content_top, left_w, content_h);
        let detail_x = list.x + list.w + 40. * sc;
        let detail = Rect::new(detail_x, content_top, (grid.content_x + grid.content_w - detail_x).max(200. * sc), content_h);

        // Chronological slot index
        let count_text = if page.ready {
            format!("{} slots", page.slots.len())
        } else {
            "Busy...".to_owned()
        };
        body(s, Rect::new(list.x, list.y, list.w * 0.5, 24. * sc), "SAVE INDEX", 13. * sc, t.text_muted, 0);
        body(s, Rect::new(list.x + list.w * 0.5, list.y, list.w * 0.5, 24. * sc), &count_text, 13. * sc, t.text_muted, 2);
        draw_hairline(s, list.x, list.y + 28. * sc, list.w, t);

        let rows_top = list.y + 36. * sc;
        let row_h = 44. * sc;
        let row_pitch = 48. * sc;
        let visible = (((list.y + list.h - rows_top) / row_pitch).floor() as usize).max(1);
        let key = Some((page.generation, page.selected_index));
        if self.selection != key {
            let idx = page.selected_index.saturating_sub(1) as usize;
            self.first = self.first.clamp((idx + 1).saturating_sub(visible), idx);
            self.selection = key;
            self.detail_offset = 0;
        }
        if !modal && over(list) {
            self.first = self.first.saturating_add_signed(-p.wheel.signum() as isize);
        }
        self.first = self.first.min(page.slots.len().saturating_sub(visible));
        for (i, item) in page.slots.iter().skip(self.first).take(visible).enumerate() {
            let r = Rect::new(list.x, rows_top + i as f32 * row_pitch, list.w, row_h);
            let focused = item.index == page.selected_index;
            let hover = !modal && over(r);
            out.hovered |= hover;
            draw_setting_row(s, r, focused, hover);
            let ink = if focused { BONE } else { t.text_primary };
            let name = if item.title.is_empty() {
                if item.action == "save" { "Empty slot" } else { "-" }
            } else {
                &item.title
            };
            body(s, Rect::new(r.x + 12. * sc, r.y, 32. * sc, r.h), &format!("{:02}", item.index), 13. * sc, if focused { t.accent } else { t.text_muted }, 0);
            body(s, Rect::new(r.x + 48. * sc, r.y, r.w - 208. * sc, r.h), name, 14. * sc, ink, 0);
            let stamp = format!("{}  {}", item.date, item.time);
            body(s, Rect::new(r.x + r.w - 156. * sc, r.y, 144. * sc, r.h), stamp.trim(), 12. * sc, t.text_muted, 2);
            if hover && p.left_pressed {
                out.action = SelectSlot(item.index - 1);
            }
        }
        if page.slots.len() > visible {
            let track_h = (visible as f32 * row_pitch - 4. * sc).max(20. * sc);
            let thumb_h = (track_h * visible as f32 / page.slots.len() as f32).max(24. * sc);
            let max_first = (page.slots.len() - visible) as f32;
            let thumb_y = rows_top + (track_h - thumb_h) * (self.first as f32 / max_first);
            s.rect(list.x + list.w + 8. * sc, rows_top, 2., track_h, t.surface_border.to_array(), 1.);
            s.rect(list.x + list.w + 8. * sc, thumb_y, 2., thumb_h, t.text_muted.to_array(), 1.);
        }

        // Right detail / action inspector
        s.rect(detail.x - 16. * sc, detail.y, 1., detail.h, t.surface_border.to_array(), 0.);
        if let Some(item) = row {
            let name = if item.title.is_empty() {
                if item.action == "save" { "Empty slot" } else { "Slot" }
            } else {
                &item.title
            };
            display(s, fonts, Rect::new(detail.x, detail.y, detail.w, 40. * sc), name, 28. * sc, t.text_primary, 0);
            let stamp = format!("Slot {}   ·   {}  {}", item.index, item.date, item.time);
            body(s, Rect::new(detail.x, detail.y + 42. * sc, detail.w, 24. * sc), &stamp, 13. * sc, t.text_muted, 0);
            if !item.mission_title.is_empty() {
                body(s, Rect::new(detail.x, detail.y + 72. * sc, detail.w, 26. * sc), &item.mission_title, 15. * sc, t.accent, 0);
            }
            let desc_y = detail.y + 108. * sc;
            let desc_h = (detail.h - 180. * sc).max(40. * sc);
            if !modal && over(detail) {
                self.detail_offset = self
                    .detail_offset
                    .saturating_add_signed(-p.wheel.signum() as isize);
            }
            self.detail_offset = wrapped(
                s,
                &item.description,
                Rect::new(detail.x, desc_y, detail.w, desc_h),
                t,
                self.detail_offset,
            );
            let label = match item.action {
                "overwrite" => "Overwrite Save",
                "load" => "Load Game",
                "save" => "Save Game",
                _ => "Unavailable",
            };
            let by = detail.y + detail.h - 46. * sc;
            let bw = if item.can_delete { (detail.w - 12. * sc) * 0.56 } else { detail.w };
            let primary_r = Rect::new(detail.x, by, bw, 42. * sc);
            let primary_enabled = page.ready && item.can_action;
            let primary_hover = !modal && primary_enabled && over(primary_r);
            out.hovered |= primary_hover;
            draw_wayfinding_bar(
                s,
                primary_r,
                if !primary_enabled {
                    t.surface_alt
                } else if primary_hover {
                    wash(t)
                } else {
                    BONE
                },
            );
            body(
                s,
                primary_r,
                label,
                15. * sc,
                if !primary_enabled || primary_hover { t.text_primary } else { t.surface_bg },
                1,
            );
            if primary_hover && p.left_pressed {
                out.action = self.open_confirm(page, false);
            }
            if item.can_delete {
                let del_r = Rect::new(detail.x + bw + 12. * sc, by, detail.w - bw - 12. * sc, 42. * sc);
                let del_hover = !modal && page.ready && over(del_r);
                out.hovered |= del_hover;
                s.outline(del_r.x, del_r.y, del_r.w, del_r.h, t.danger.with_alpha(if del_hover { 1.0 } else { 0.65 }).to_array(), 0., 1.);
                if del_hover {
                    s.rect(del_r.x, del_r.y, del_r.w, del_r.h, t.danger.with_alpha(0.18).to_array(), 0.);
                }
                body(s, del_r, "Delete", 14. * sc, t.danger, 1);
                if del_hover && p.left_pressed {
                    out.action = self.open_confirm(page, true);
                }
            }
        } else {
            body(
                s,
                Rect::new(detail.x, detail.y + 8. * sc, detail.w, 30. * sc),
                if page.slots.is_empty() { "No save slots available" } else { "Select a slot" },
                15. * sc,
                t.text_muted,
                0,
            );
        }

        draw_footer_legend(
            s,
            Rect { w: hint.x - footer.x, ..footer },
            sc,
            t,
            [("↑", "↓", "Select"), ("Enter", "", "Confirm"), ("", "", "")],
        );
        draw_hairline(s, hint.x, hint.y - 7. * sc, hint.w, t);
        if over(hint) && !modal {
            out.hovered = true;
            draw_wayfinding_bar(s, hint, wash(t));
            if p.left_pressed {
                out.action = Back;
            }
        }
        draw_shortcut(s, hint, sc, t, ("Esc", "", "Back"));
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
        let (sw, sh) = (s.width, s.height);
        let sc = EditorialGrid::new(sw, sh).scale;
        let is_delete = kind == SaveLoadConfirmKind::Delete;
        let accent = if kind == SaveLoadConfirmKind::Load { t.accent } else { t.danger };
        let title = match kind {
            SaveLoadConfirmKind::Delete => "DELETE SAVE",
            SaveLoadConfirmKind::Overwrite => "OVERWRITE SAVE",
            SaveLoadConfirmKind::Load => "LOAD GAME",
        };
        s.rect(0.0, 0.0, sw, sh, [0.0, 0.0, 0.0, 0.72], 0.0);
        let mw = (sw * 0.90).min(480.0 * sc);
        let mh = 196.0 * sc;
        let m = Rect::new((sw - mw) * 0.5, (sh - mh) * 0.5, mw, mh);
        s.rect(m.x, m.y, m.w, m.h, t.surface_bg.with_alpha(0.97).to_array(), 0.0);
        s.outline(m.x, m.y, m.w, m.h, t.surface_border.to_array(), 0.0, 1.0);
        s.rect(m.x, m.y, m.w, 2.0 * sc, accent.to_array(), 0.0);
        display(s, fonts, Rect::new(m.x + 28. * sc, m.y + 20. * sc, m.w - 56. * sc, 36. * sc), title, 28. * sc, t.text_primary, 0);
        s.push_clip(m.x + 28. * sc, m.y + 64. * sc, m.w - 56. * sc, 52. * sc);
        body(
            s,
            Rect::new(m.x + 28. * sc, m.y + 64. * sc, m.w - 56. * sc, 26. * sc),
            &format!("Slot {:02}   ·   {}", item.index, item.title),
            15. * sc,
            t.text_muted,
            0,
        );
        s.pop_clip();
        let accept = if is_delete { "Delete" } else { "Confirm" };
        let bw = (m.w - 68. * sc) * 0.5;
        let by = m.y + m.h - 62. * sc;
        for (i, label) in ["Cancel", accept].into_iter().enumerate() {
            let r = Rect::new(m.x + 28. * sc + i as f32 * (bw + 12. * sc), by, bw, 40. * sc);
            let hover = r.contains(p.x, p.y);
            out.hovered |= hover;
            if i == 1 {
                draw_wayfinding_bar(
                    s,
                    r,
                    if is_delete {
                        t.danger.with_alpha(if hover { 1.0 } else { 0.88 })
                    } else if hover {
                        wash(t)
                    } else {
                        BONE
                    },
                );
                body(s, r, label, 15. * sc, if is_delete || !hover { t.surface_bg } else { t.text_primary }, 1);
            } else {
                s.outline(r.x, r.y, r.w, r.h, t.surface_border.to_array(), 0.0, 1.0);
                if hover {
                    s.rect(r.x, r.y, r.w, r.h, wash(t).to_array(), 0.0);
                }
                body(s, r, label, 14. * sc, t.text_primary, 1);
            }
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
        let grid = EditorialGrid::new(surface.width, surface.height);
        let sc = grid.scale;
        let header_y = ((surface.height - 720. * sc) * 0.5 + 40. * sc).round();
        let content_top = header_y + 64. * sc;
        let footer = grid.footer(surface.height);
        let hint = grid.dismissal(surface.height);
        let content_h = (footer.y - content_top - 26. * sc).max(120. * sc);
        let list_w = (grid.content_w * 0.56).min(640. * sc);
        let detail_x = grid.content_x + list_w + 40. * sc;
        let detail_w = (grid.content_x + grid.content_w - detail_x).max(200. * sc);
        let by = content_top + content_h - 46. * sc;
        let bw = (detail_w - 12. * sc) * 0.56;
        let load_pt = (detail_x + bw * 0.5, by + 20. * sc);
        let del_pt = (detail_x + bw + 24. * sc, by + 20. * sc);
        let slot2_pt = (grid.content_x + 40. * sc, content_top + 36. * sc + 48. * sc + 20. * sc);
        let stock_pt = (grid.content_x + grid.content_w - 40. * sc, header_y + 18. * sc);
        let back_pt = (hint.x + hint.w * 0.5, hint.y + hint.h * 0.5);
        let mw = (surface.width * 0.90).min(480.0 * sc);
        let mh = 196.0 * sc;
        let mx = (surface.width - mw) * 0.5;
        let my = (surface.height - mh) * 0.5;
        let confirm_accept_pt = (mx + mw - 60. * sc, my + mh - 42. * sc);
        let confirm_cancel_pt = (mx + 60. * sc, my + mh - 42. * sc);

        // Open confirm modal via primary Load button
        assert_eq!(click(load_pt.0, load_pt.1), None);
        // While modal is open, background slot/stock/back/delete clicks are blocked
        for (x, y) in [slot2_pt, stock_pt, back_pt, del_pt] {
            assert_eq!(click(x, y), None);
        }
        // Accept confirm dispatches ConfirmPrimary
        assert_eq!(click(confirm_accept_pt.0, confirm_accept_pt.1), ConfirmPrimary(11));
        // Re-open delete confirm and cancel it
        assert_eq!(click(del_pt.0, del_pt.1), None);
        assert_eq!(click(confirm_cancel_pt.0, confirm_cancel_pt.1), None);
        // Normal interaction resumes cleanly
        assert_eq!(click(slot2_pt.0, slot2_pt.1), SelectSlot(1));
        assert_eq!(click(stock_pt.0, stock_pt.1), ToggleCustom);
        assert_eq!(click(back_pt.0, back_pt.1), Back);
    }

    #[test]
    fn pill_fits_top_right() {
        let r = CustomSaveLoadMenu::stock_pill_rect(1280.0);
        assert_eq!((r.x, r.y, r.w, r.h), (1084.0, 14.0, 182.0, 32.0));
        assert!(r.x + r.w <= 1280.0 - 14.0 && r.y + r.h < 720.0);
    }
}
