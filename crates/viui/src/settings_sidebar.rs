//! Compact non-occluding Settings Quick-Category Pill Bar docked cleanly above the native
//! Settings screen (`y = 6..42 px`). Never covers native Settings rows or left margins.

use pengvin_mod::overlay::Overlay;

use crate::custom_settings::SettingsTabInfo;
use crate::input::PointerFrame;
use crate::render::{CustomFontCache, Rect, draw_button};
use crate::theme::{PackManager, ResolvedTheme};

/// Exact screen-space bounds of the compact top quick-category pill bar.
/// Clears PengVIn's top-left perf HUD (`x >= 180`) and ends above native Settings rows (`y <= 42`).
pub fn bar_rect(screen_w: f32) -> Rect {
    let sw = screen_w.max(640.0);
    let x = 180.0_f32.min(sw * 0.16);
    let w = (sw - x - 24.0).max(320.0);
    Rect::new(x, 6.0, w, 36.0)
}

#[derive(Clone, Debug, Default)]
pub struct SettingsSidebarOutput {
    pub select_tab: Option<usize>,
    pub toggle_sidebar_layout: bool,
    pub pack_changed: bool,
}

pub struct SettingsSidebar {
    pub enabled: bool,
}

impl Default for SettingsSidebar {
    fn default() -> Self {
        Self { enabled: false }
    }
}

impl SettingsSidebar {
    #[allow(clippy::too_many_arguments)]
    pub fn render_and_interact(
        &mut self,
        surface: &Overlay,
        _fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        packs: &mut PackManager,
        theme: &ResolvedTheme,
        settings_open: bool,
        tabs: &[SettingsTabInfo],
        interactive: bool,
    ) -> SettingsSidebarOutput {
        let mut out = SettingsSidebarOutput::default();
        if !self.enabled || !settings_open || tabs.is_empty() {
            return out;
        }

        let bar = bar_rect(surface.width);
        surface.rect(
            bar.x,
            bar.y,
            bar.w,
            bar.h,
            theme.surface_bg.with_alpha(0.94).to_array(),
            9.0,
        );
        surface.outline(
            bar.x,
            bar.y,
            bar.w,
            bar.h,
            theme.surface_border.with_alpha(0.9).to_array(),
            9.0,
            1.1,
        );
        surface.rect(
            bar.x + 8.0,
            bar.y + bar.h - 2.0,
            (bar.w - 16.0).max(0.0),
            2.0,
            theme.accent.with_alpha(0.75).to_array(),
            1.0,
        );

        let tab_count = tabs.len();
        let pad = 6.0_f32;
        let gap = 5.0_f32;
        let hide_w = 64.0_f32;
        let theme_w = 68.0_f32;
        let util_w = hide_w + gap + theme_w;
        let tabs_w = (bar.w - pad * 2.0 - util_w - 8.0).max(160.0);
        let pill_w = ((tabs_w - gap * (tab_count.saturating_sub(1) as f32)) / tab_count as f32)
            .clamp(1.0, 96.0);
        let btn_h = bar.h - 10.0;
        let by = bar.y + 5.0;

        for (idx, tab) in tabs.iter().enumerate() {
            let label = crate::custom_help::fit_label(surface, &tab.label, pill_w - 8., 0.8);
            let r = Rect::new(bar.x + pad + idx as f32 * (pill_w + gap), by, pill_w, btn_h);
            let hov = interactive && r.contains(pointer.x, pointer.y);
            let active = tab.selected;
            draw_button(surface, r, &label, active, hov, true, theme);
            if interactive && pointer.left_pressed && hov {
                out.select_tab = Some(tab.index);
            }
        }

        // Right-aligned utility pills: Theme cycle + Hide Bar (guaranteed inside bar bounds).
        let hide_r = Rect::new(bar.x + bar.w - pad - hide_w, by, hide_w, btn_h);
        let theme_r = Rect::new(hide_r.x - gap - theme_w, by, theme_w, btn_h);

        let th_hov = interactive && theme_r.contains(pointer.x, pointer.y);
        draw_button(surface, theme_r, "Theme", false, th_hov, true, theme);
        if interactive && pointer.left_pressed && th_hov && packs.select_next_pack() {
            out.pack_changed = true;
        }

        let hd_hov = interactive && hide_r.contains(pointer.x, pointer.y);
        draw_button(surface, hide_r, "Stock", false, hd_hov, true, theme);
        if interactive && pointer.left_pressed && hd_hov {
            out.toggle_sidebar_layout = true;
        }

        out
    }
}
