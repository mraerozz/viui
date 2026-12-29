//! PengVIn page bound to the shared Settings snapshot. Host routing is separate.
#![allow(dead_code)]
use crate::custom_settings::{
    SettingItemInfo, SettingValueKind, SettingsMutation, SettingsSnapshot,
};
use crate::input::PointerFrame;
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell, draw_slider};
use crate::theme::{PackManager, ResolvedTheme};
use pengvin_mod::overlay::Overlay;

#[derive(Default, Debug)]
pub struct CustomPengvinOutput {
    pub select_tab: Option<usize>,
    pub back_to_pause: bool,
    pub toggle_custom_mode: bool,
    pub pack_changed: bool,
    pub mutation: Option<SettingsMutation>,
    pub hovered: bool,
}
pub struct CustomPengvinMenu {
    pub enabled: bool,
    pub snapshot: SettingsSnapshot,
    tab_scroll: f32,
    scroll: f32,
    selected: Option<usize>,
    drag: Option<usize>,
    tab: Option<usize>,
}
impl Default for CustomPengvinMenu {
    fn default() -> Self {
        Self {
            enabled: true,
            snapshot: SettingsSnapshot::default(),
            tab_scroll: 0.,
            scroll: 0.,
            selected: None,
            drag: None,
            tab: None,
        }
    }
}
pub(crate) fn action_mutation_for_item(item: &SettingItemInfo) -> Option<SettingsMutation> {
    if item.disabled || item.state != 0 || !matches!(item.kind, SettingValueKind::Action) {
        return None;
    }
    Some(if item.action_hash != 0 {
        SettingsMutation::TriggerPengvinAction {
            action_hash: item.action_hash,
        }
    } else {
        SettingsMutation::TriggerAction { ptr: item.ptr }
    })
}
pub(crate) fn int_mutation(item: &SettingItemInfo, value: i32) -> SettingsMutation {
    let ptr = item.ptr;
    if item.is_u8 {
        SettingsMutation::SetU8 {
            ptr,
            value: value.clamp(0, 255) as u8,
        }
    } else if item.is_64bit {
        SettingsMutation::SetInt64 {
            ptr,
            value: value.into(),
        }
    } else {
        SettingsMutation::SetInt { ptr, value }
    }
}

fn pengvin_layout_rects(sw: f32, sh: f32) -> [Rect; 4] {
    let w = sw - 64.;
    let h = sh - 120.;
    let left = w * 0.18;
    let right = w * 0.24;
    [
        Rect::new(32., 28., w, 56.),
        Rect::new(32., 96., left, h),
        Rect::new(44. + left, 96., w - left - right - 24., h),
        Rect::new(sw - 32. - right, 96., right, h),
    ]
}

pub(crate) fn value_label(item: &SettingItemInfo) -> &str {
    if !item.live_value.trim().is_empty() {
        return &item.live_value;
    }
    item.options
        .get(item.selected_option)
        .filter(|s| !s.trim().is_empty())
        .map(String::as_str)
        .unwrap_or_else(|| match &item.kind {
            SettingValueKind::HashEnum { label, .. } if item.display_value.trim().is_empty() => label,
            _ => &item.display_value,
        })
}

impl CustomPengvinMenu {
    pub fn clear_snapshot(&mut self) {
        *self = Self {
            enabled: self.enabled,
            ..Default::default()
        };
    }
    pub fn stock_pill_rect(sw: f32) -> Rect {
        Rect::new(sw - 178., 10., 164., 30.)
    }
    pub fn render_stock_pill(
        &mut self,
        surface: &Overlay,
        p: PointerFrame,
        t: &ResolvedTheme,
        interactive: bool,
    ) -> CustomPengvinOutput {
        let r = Self::stock_pill_rect(surface.width);
        let hovered = interactive && r.contains(p.x, p.y);
        draw_button(surface, r, "VIUI PengVIn", true, hovered, true, t);
        CustomPengvinOutput {
            hovered,
            toggle_custom_mode: hovered && p.left_pressed,
            ..Default::default()
        }
    }
    pub fn render_and_interact(
        &mut self,
        keys: crate::luau_runtime::MenuKeys,
        s: &Overlay,
        fonts: &mut CustomFontCache,
        p: PointerFrame,
        packs: &mut PackManager,
        t: &ResolvedTheme,
        interactive: bool,
    ) -> CustomPengvinOutput {
        let [bar, rail, list, details] = pengvin_layout_rects(s.width, s.height);
        let over = |r: Rect| interactive && r.contains(p.x, p.y);
        let mut out = CustomPengvinOutput {
            hovered: [bar, rail, list, details].into_iter().any(over),
            ..Default::default()
        };
        let tab_changed = self.tab != Some(self.snapshot.active_tab);
        if tab_changed {
            self.tab = Some(self.snapshot.active_tab);
            self.scroll = 0.;
            self.drag = None;
            self.selected = None;
        }
        if !interactive || p.left_released || (!p.left_down && !p.left_pressed) {
            self.drag = None;
        }
        s.rect(
            0.,
            0.,
            s.width,
            s.height,
            t.surface_bg.with_alpha(0.96).to_array(),
            0.,
        );
        s.rect(bar.x, bar.y, bar.w, bar.h, t.surface_alt.to_array(), 10.);
        fonts.draw_heading(s, bar.x + 18., bar.y + 18., "PENGVIN", 19., t.accent);
        let back = Rect::new(bar.x + bar.w - 132., bar.y + 12., 120., 32.);
        let stock = Rect::new(back.x - 166., back.y, 156., 32.);
        let pack = Rect::new(
            bar.x + 146.,
            back.y,
            (stock.x - bar.x - 160.).min(280.),
            32.,
        );
        draw_button(s, back, "Back [Esc]", false, over(back), true, t);
        draw_button(s, stock, "Stock PengVIn", false, over(stock), true, t);
        let name = crate::custom_help::fit_label(
            s,
            &packs.active_pack().manifest.name,
            pack.w - 30.,
            0.84,
        );
        draw_button(s, pack, &name, true, over(pack), true, t);
        out.back_to_pause = over(back) && p.left_pressed;
        out.toggle_custom_mode = over(stock) && p.left_pressed;
        out.pack_changed = over(pack) && p.left_pressed && packs.select_next_pack();

        draw_panel_shell(s, fonts, rail, "TABS", "[Q] [E]", t);
        draw_panel_shell(s, fonts, list, "OPTIONS", "", t);
        draw_panel_shell(s, fonts, details, "DETAILS", "", t);
        let inset = |r: Rect| Rect::new(r.x + 12., r.y + 46., r.w - 24., r.h - 58.);
        let tabs = inset(rail);
        let rows = inset(list);
        let scroll = |offset: &mut f32, r: Rect, height: f32| {
            if over(r) {
                *offset -= p.wheel as f32 * 44.;
            }
            *offset = offset.clamp(0., (height - r.h).max(0.));
        };
        if tab_changed {
            let y = self.snapshot.active_tab as f32 * 42.;
            self.tab_scroll = self.tab_scroll.min(y).max(y + 42. - tabs.h);
        }
        scroll(
            &mut self.tab_scroll,
            tabs,
            self.snapshot.tabs.len() as f32 * 42.,
        );
        s.push_clip(tabs.x, tabs.y, tabs.w, tabs.h);
        for (i, tab) in self.snapshot.tabs.iter().enumerate() {
            let r = Rect::new(
                tabs.x,
                tabs.y + i as f32 * 42. - self.tab_scroll,
                tabs.w,
                36.,
            );
            let active = tab.selected;
            let hovered = over(tabs) && over(r);
            draw_button(
                s,
                r,
                &crate::custom_help::fit_label(s, &tab.label, r.w - 30., 0.84),
                active,
                hovered,
                true,
                t,
            );
            if hovered && p.left_pressed && !active {
                out.select_tab = Some(tab.index);
            }
        }
        s.pop_clip();
        let height = self
            .snapshot
            .sections
            .iter()
            .map(|sec| sec.items.len() as f32 * 52. + if sec.title.is_empty() { 0. } else { 28. })
            .sum();
        if interactive {
            let mut selected = self.selected.unwrap_or_default();
            out.mutation = crate::custom_settings::keyboard_row(&self.snapshot, keys,
                &mut selected, &mut self.scroll, rows.h, true);
            self.selected = (selected != 0).then_some(selected);
        }
        scroll(&mut self.scroll, rows, height);
        let mut y = rows.y - self.scroll;
        s.push_clip(rows.x, rows.y, rows.w, rows.h);
        for sec in &self.snapshot.sections {
            if !sec.title.is_empty() {
                s.text(
                    rows.x + 4.,
                    y + 5.,
                    &sec.title,
                    0.76,
                    t.accent.to_array(),
                    0,
                );
                y += 28.;
            }
            for item in &sec.items {
                let row = Rect::new(rows.x, y, rows.w, 46.);
                y += 52.;
                if (row.y + row.h < rows.y || row.y > rows.y + rows.h)
                    && self.drag != Some(item.ptr)
                {
                    continue;
                }
                let hovered = over(rows) && over(row);
                if hovered && self.drag.is_none() && (p.left_pressed || p.dx != 0. || p.dy != 0.) {
                    self.selected = Some(item.ptr);
                }
                let disabled = item.disabled || item.state != 0;
                let hot = hovered && !disabled;
                let selected = self.selected == Some(item.ptr);
                let bg = if selected {
                    t.accent_soft
                } else {
                    t.surface_alt
                };
                s.rect(
                    row.x,
                    row.y,
                    row.w,
                    row.h,
                    bg.with_alpha(if disabled { 0.32 } else { 0.8 }).to_array(),
                    7.,
                );
                let text = if disabled {
                    t.text_muted
                } else {
                    t.text_primary
                };
                let w = (row.w * 0.44).min(248.);
                let ctl = Rect::new(row.x + row.w - w - 12., row.y + 8., w, 30.);
                let title = crate::custom_help::fit_label(s, &item.title, ctl.x - row.x - 24., 0.8);
                s.text(row.x + 12., row.y + 15., &title, 0.8, text.to_array(), 0);
                let clicked = hot && p.left_pressed;
                let ptr = item.ptr;
                let label = value_label(item);
                match &item.kind {
                    SettingValueKind::Bool(on) => {
                        let x = ctl.x + ctl.w - 50.;
                        s.rect(
                            x,
                            ctl.y + 3.,
                            50.,
                            24.,
                            if *on && !disabled {
                                t.accent
                            } else {
                                t.surface_border
                            }
                            .to_array(),
                            12.,
                        );
                        s.circle(
                            x + if *on { 38. } else { 12. },
                            ctl.y + 15.,
                            9.,
                            text.to_array(),
                            0.,
                        );
                        s.text(
                            x - 10.,
                            ctl.y + 7.,
                            &crate::custom_help::fit_label(s, label, w - 64., 0.78),
                            0.78,
                            text.to_array(),
                            2,
                        );
                        if clicked {
                            out.mutation = Some(SettingsMutation::SetBool { ptr, value: !*on });
                        }
                    }
                    SettingValueKind::Float { .. } | SettingValueKind::IntSlider { .. } => {
                        let (v, min, max) = match item.kind {
                            SettingValueKind::Float { val, min, max, .. } => (val, min, max),
                            SettingValueKind::IntSlider { val, min, max, .. } => {
                                (val as f32, min as f32, max as f32)
                            }
                            _ => unreachable!(),
                        };
                        let span = (max - min).max(f32::EPSILON);
                        draw_slider(
                            s,
                            ctl,
                            "",
                            &crate::custom_help::fit_label(s, label, w, 0.8),
                            (v - min) / span,
                            hot,
                            if disabled { t.text_muted } else { t.accent },
                            t,
                        );
                        if clicked && over(ctl) {
                            self.drag = Some(ptr);
                        }
                        if self.drag == Some(ptr)
                            && interactive
                            && !disabled
                            && (p.left_down || clicked)
                        {
                            let next = min + ((p.x - ctl.x) / w).clamp(0., 1.) * span;
                            out.mutation = Some(match item.kind {
                                SettingValueKind::IntSlider { step, .. } => {
                                    let step = step.max(1) as f32;
                                    int_mutation(
                                        item,
                                        (min + ((next - min) / step).round() * step)
                                            .clamp(min, max.max(min))
                                            as i32,
                                    )
                                }
                                _ => SettingsMutation::SetFloat { ptr, value: next },
                            });
                        }
                    }
                    SettingValueKind::Int { .. } | SettingValueKind::HashEnum { .. } => {
                        let prev = Rect::new(ctl.x, ctl.y, 30., 30.);
                        let next = Rect::new(ctl.x + w - 30., ctl.y, 30., 30.);
                        draw_button(s, prev, "<", false, hot && over(prev), !disabled, t);
                        draw_button(s, next, ">", false, hot && over(next), !disabled, t);
                        s.text(
                            ctl.x + w / 2.,
                            ctl.y + 7.,
                            &crate::custom_help::fit_label(s, label, w - 70., 0.76),
                            0.76,
                            text.to_array(),
                            1,
                        );
                        if clicked && (over(prev) || over(next)) {
                            let forward = over(next);
                            out.mutation = match item.kind {
                                SettingValueKind::Int {
                                    val,
                                    min,
                                    max,
                                    step,
                                } => {
                                    let step = step.max(1);
                                    Some(int_mutation(
                                        item,
                                        if forward {
                                            val.saturating_add(step).min(max)
                                        } else {
                                            val.saturating_sub(step).max(min)
                                        },
                                    ))
                                }
                                SettingValueKind::HashEnum { idx, max, .. } if max > 0 => {
                                    let idx = if forward {
                                        if idx >= max { 0 } else { idx + 1 }
                                    } else if idx <= 0 {
                                        max
                                    } else {
                                        idx - 1
                                    };
                                    Some(SettingsMutation::SetHashEnumIndex { ptr, idx })
                                }
                                _ => None,
                            };
                        }
                    }
                    SettingValueKind::Action => {
                        draw_button(s, ctl, "Run", false, hot, !disabled, t);
                        if clicked {
                            out.mutation = action_mutation_for_item(item);
                        }
                    }
                    _ => s.text(
                        ctl.x + w,
                        ctl.y + 7.,
                        &crate::custom_help::fit_label(s, label, w, 0.78),
                        0.78,
                        text.to_array(),
                        2,
                    ),
                }
            }
        }
        s.pop_clip();
        if height > rows.h {
            let h = rows.h * rows.h / height;
            s.rect(
                rows.x + rows.w + 4.,
                rows.y + self.scroll / height * rows.h,
                4.,
                h,
                t.accent.to_array(),
                2.,
            );
        }
        let mut items = self.snapshot.sections.iter().flat_map(|sec| &sec.items);
        if let Some(item) = items
            .clone()
            .find(|i| Some(i.ptr) == self.selected)
            .or_else(|| items.next())
        {
            let area = inset(details);
            s.push_clip(area.x, area.y, area.w, area.h);
            let mut y = area.y;
            let reason = if item.disabled || item.state != 0 {
                if item.disabled_reason.is_empty() {
                    "Disabled"
                } else {
                    &item.disabled_reason
                }
            } else {
                ""
            };
            for (text, scale, color) in [
                (item.title.as_str(), 0.94, t.text_primary),
                (value_label(item), 0.86, t.accent),
                (reason, 0.78, t.accent),
                (item.desc.as_str(), 0.78, t.text_muted),
            ] {
                if text.is_empty() {
                    continue;
                }
                for line in crate::custom_settings::wrap_text(text, (area.w / 8.) as usize) {
                    for part in crate::custom_help::split_to_width(s, &line, area.w, scale) {
                        s.text(area.x, y, part, scale, color.to_array(), 0);
                        y += 21.;
                    }
                }
                y += 10.;
            }
            s.pop_clip();
        }
        out
    }
}

#[cfg(test)]
pub(crate) fn test_action(action_hash: u32) -> SettingItemInfo {
    SettingItemInfo {
        ptr: 0x12345678,
        action_hash,
        template_hash: crate::custom_settings::TPL_ACTION,
        format_hash: 0,
        alt_format_hash: 0,
        converter_vt_rva: 0,
        state: 0,
        disabled: false,
        disabled_reason: String::new(),
        is_64bit: false,
        is_u8: false,
        raw_fields: [0; 5],
        title: "Action".into(),
        desc: String::new(),
        display_value: "Run".into(),
        live_value: String::new(),
        options: vec![],
        option_count: 0,
        selected_option: 0,
        kind: SettingValueKind::Action,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stepper_and_detail_share_live_selected_and_display_fallbacks() {
        let mut item = test_action(0);
        item.kind = SettingValueKind::Int { val: 1, min: 0, max: 1, step: 1 };
        item.options = vec!["Zero".into(), "One".into()];
        item.selected_option = 1;
        item.display_value = "1".into();
        item.live_value = "Live".into();
        assert_eq!(value_label(&item), "Live");
        item.live_value = "  ".into();
        assert_eq!(value_label(&item), "One");
        item.disabled = true;
        item.options[1] = "0".into();
        assert_eq!(value_label(&item), "0");
        item.options[1].clear();
        assert_eq!(value_label(&item), "1");
        item.selected_option = 2;
        assert_eq!(value_label(&item), "1");
    }

    #[test]
    fn panels_and_pill_fit() {
        let [top, left, center, right] = pengvin_layout_rects(1280., 720.);
        assert!(
            top.y + top.h <= left.y
                && left.x + left.w <= center.x
                && center.x + center.w <= right.x
        );
        for r in [
            top,
            left,
            center,
            right,
            CustomPengvinMenu::stock_pill_rect(1280.),
        ] {
            assert!(r.x >= 0. && r.y >= 0. && r.x + r.w <= 1280. && r.y + r.h <= 720.);
        }
    }
    #[test]
    fn actions_route_by_hash() {
        let mut item = test_action(77);
        assert_eq!(
            action_mutation_for_item(&item),
            Some(SettingsMutation::TriggerPengvinAction { action_hash: 77 })
        );
        item.action_hash = 0;
        assert_eq!(
            action_mutation_for_item(&item),
            Some(SettingsMutation::TriggerAction { ptr: item.ptr })
        );
        item.disabled = true;
        assert_eq!(action_mutation_for_item(&item), None);
    }
}
