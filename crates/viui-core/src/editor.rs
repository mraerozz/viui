//! In-game live HUD Layout & Theme Editor (`Shift+F8`).
//!
//! Supports direct on-screen drag/resize/snap of HUD & panel boxes, live `fwui` + overlay color
//! customization, instant folder-pack switching, and atomic Save / Export to `packs/<id>/`.

use crate::host::draw::Overlay;

use crate::input::PointerFrame;
use crate::layout::HudElementLayout;
use crate::render::{
    CustomFontCache, Rect, draw_button, draw_editor_cursor, draw_panel_shell, draw_slider,
    draw_swatch,
};
use crate::theme::{ColorRgba, PackManager, ResolvedTheme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorTab {
    Layout,
    Theme,
    Packs,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DragMode {
    None,
    MoveElement {
        idx: usize,
        origin_ptr: [f32; 2],
        origin_offset: [f32; 2],
    },
    ResizeElement(usize),
    ResizeMinimap {
        idx: usize,
        origin_ptr: [f32; 2],
        base_size: [f32; 2],
        scale: f32,
    },
    MoveDock,
    Slider(SliderKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SliderKind {
    ElementScale,
    MinimapThickness,
    MinimapPadding,
    TintStrength,
    CornerRadius,
    AccentR,
    AccentG,
    AccentB,
    BgR,
    BgG,
    BgB,
}

/// Side-effect returned from one frame of editor interaction.
#[derive(Clone, Debug, Default)]
pub struct EditorOutput {
    pub pack_changed: bool,
    pub toggle_vehicle_panel: bool,
    pub close_editor: bool,
    pub toast: Option<String>,
}

const ACCENT_PRESETS: [(&str, &str); 7] = [
    ("Cyan", "#00D8FFFF"),
    ("Crimson", "#FF3D5AFF"),
    ("Amber", "#FFB638FF"),
    ("Emerald", "#2CE69BFF"),
    ("Violet", "#A86BFFFF"),
    ("Pink", "#FF5CB8FF"),
    ("Ice", "#E2EEFFFF"),
];

pub struct HudThemeEditor {
    pub open: bool,
    tab: EditorTab,
    selected_elem: usize,
    drag: DragMode,
    dock_pos: [f32; 2],
    pack_page: usize,
    export_counter: u32,
    status_line: String,
}

impl Default for HudThemeEditor {
    fn default() -> Self {
        Self {
            open: false,
            tab: EditorTab::Layout,
            selected_elem: 0,
            drag: DragMode::None,
            dock_pos: [368.0, 32.0],
            pack_page: 0,
            export_counter: 1,
            status_line: "Drag boxes or edit tokens live.".into(),
        }
    }
}

impl HudThemeEditor {
    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        if !self.open {
            self.drag = DragMode::None;
        }
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
        self.drag = DragMode::None;
    }

    pub fn set_tab(&mut self, tab: EditorTab) {
        self.tab = tab;
    }

    pub fn render_and_interact(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        packs: &mut PackManager,
        discovered_movies: &[u32],
        vehicle_panel_open: bool,
        live_minimap_rect: Option<Rect>,
    ) -> EditorOutput {
        let mut out = EditorOutput::default();
        if !self.open {
            return out;
        }

        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);
        let theme = packs.active_pack().theme.resolve();

        if pointer.left_released {
            self.drag = DragMode::None;
        }

        // 1. Subtle editor backdrop & snap grid.
        surface.rect(0.0, 0.0, sw, sh, [0.02, 0.03, 0.06, 0.24], 0.0);
        if packs.active_pack().layout.snap_enabled {
            draw_snap_grid(surface, sw, sh, &theme);
        }

        // Clamp dock inside screen.
        let dock_w = 348.0_f32;
        let dock_h = 528.0_f32.min((sh - 24.0).max(400.0));
        self.dock_pos[0] = self.dock_pos[0].clamp(12.0, (sw - dock_w - 12.0).max(12.0));
        self.dock_pos[1] = self.dock_pos[1].clamp(12.0, (sh - dock_h - 12.0).max(12.0));
        let dock_rect = Rect::new(self.dock_pos[0], self.dock_pos[1], dock_w, dock_h);

        // 2. Interactive HUD & panel gizmo boxes across the screen.
        let elem_count = packs.active_pack().layout.elements.len();
        if elem_count > 0 {
            self.selected_elem = self.selected_elem.min(elem_count - 1);
        }

        let pointer_in_dock = dock_rect.contains(pointer.x, pointer.y);

        // Handle active element drag/resize before drawing so visuals stay locked to cursor.
        match self.drag {
            DragMode::MoveDock if pointer.left_down => {
                self.dock_pos[0] = (self.dock_pos[0] + pointer.dx).clamp(12.0, (sw - dock_w - 12.0).max(12.0));
                self.dock_pos[1] = (self.dock_pos[1] + pointer.dy).clamp(12.0, (sh - dock_h - 12.0).max(12.0));
            }
            DragMode::MoveElement {
                idx,
                origin_ptr,
                origin_offset,
            } if pointer.left_down => {
                let pack = packs.active_pack_mut();
                let snap = pack.layout.snap_enabled.then_some(pack.layout.snap_step);
                if let Some(elem) = pack.layout.elements.get_mut(idx) {
                    let prev = (elem.offset_x, elem.offset_y);
                    elem.set_drag_from_origin(
                        origin_offset,
                        pointer.x - origin_ptr[0],
                        pointer.y - origin_ptr[1],
                        sw,
                        sh,
                        snap,
                    );
                    if (elem.offset_x - prev.0).abs() > 0.0001
                        || (elem.offset_y - prev.1).abs() > 0.0001
                    {
                        out.pack_changed = true;
                    }
                }
            }
            DragMode::ResizeMinimap { idx, origin_ptr, base_size, scale } if pointer.left_down => {
                let next = minimap_drag_scale(scale, base_size, [
                    pointer.x - origin_ptr[0], pointer.y - origin_ptr[1],
                ]);
                if packs.active_pack().layout.elements.get(idx)
                    .is_some_and(|elem| elem.id == "minimap" && elem.scale != next)
                {
                    packs.active_pack_mut().layout.elements[idx].scale = next;
                    out.pack_changed = true;
                }
            }
            DragMode::ResizeElement(idx) if pointer.left_down && (pointer.dx != 0.0 || pointer.dy != 0.0) => {
                let pack = packs.active_pack_mut();
                if let Some(elem) = pack.layout.elements.get_mut(idx) {
                    elem.apply_resize_px(pointer.dx, pointer.dy, sw, sh);
                    out.pack_changed = true;
                }
            }
            _ => {}
        }

        let mut draw_order: Vec<(usize, Rect, Rect, bool, bool, bool)> = Vec::with_capacity(elem_count);
        for idx in 0..elem_count {
            let elem = &packs.active_pack().layout.elements[idx];
            let rect = if elem.is_vital()
                && theme.corner_radius <= 2.0
                && !elem.is_modified()
                && elem.editor_box[3] < 0.015
                && sh >= 600.0
            {
                let slot = match elem.id.as_str() {
                    "hud_health" => 0,
                    "hud_armor" => 1,
                    "hud_focus" => 2,
                    "hud_stamina" => 3,
                    _ => 0,
                };
                Rect::new(
                    0.022 * sw,
                    (0.638 + slot as f32 * 0.020) * sh,
                    0.188 * sw,
                    (0.018 * sh).max(13.0),
                )
            } else {
                editor_gizmo_rect(elem, live_minimap_rect, sw, sh)
            };
            let handle_h = rect.h.min(18.0);
            let handle = Rect::new(rect.x + rect.w - 18.0, rect.y + rect.h - handle_h, 18.0, handle_h);
            let is_sel = idx == self.selected_elem;
            let hovered_handle = !pointer_in_dock && handle.contains(pointer.x, pointer.y);
            let hovered_box = !pointer_in_dock && rect.contains(pointer.x, pointer.y);

            if pointer.left_pressed && !pointer_in_dock && self.drag == DragMode::None {
                if hovered_handle {
                    self.selected_elem = idx;
                    self.drag = if elem.id == "minimap" && elem.visible && live_minimap_rect.is_some() {
                        let scale = elem.scale.clamp(0.45, 2.0);
                        DragMode::ResizeMinimap {
                            idx,
                            origin_ptr: [pointer.x, pointer.y],
                            base_size: [rect.w / scale, rect.h / scale],
                            scale,
                        }
                    } else {
                        DragMode::ResizeElement(idx)
                    };
                } else if hovered_box {
                    self.selected_elem = idx;
                    let elem_now = &packs.active_pack().layout.elements[idx];
                    self.drag = DragMode::MoveElement {
                        idx,
                        origin_ptr: [pointer.x, pointer.y],
                        origin_offset: [elem_now.offset_x, elem_now.offset_y],
                    };
                }
            } else if hovered_box && !pointer_in_dock && pointer.right_pressed {
                self.selected_elem = idx;
                let cur_vis = packs.active_pack().layout.elements[idx].visible;
                packs.active_pack_mut().layout.elements[idx].visible = !cur_vis;
                out.pack_changed = true;
            } else if hovered_box && !pointer_in_dock && pointer.wheel != 0 {
                self.selected_elem = idx;
                let step = if pointer.wheel > 0 { 0.05 } else { -0.05 };
                let e = &mut packs.active_pack_mut().layout.elements[idx];
                e.scale = (e.scale + step).clamp(0.45, 2.0);
                out.pack_changed = true;
            }
            draw_order.push((idx, rect, handle, is_sel, hovered_box, hovered_handle));
        }
        for item in &mut draw_order {
            item.3 = item.0 == self.selected_elem;
        }
        draw_order.sort_by_key(|item| item.3);

        let rects_overlap = |a: Rect, b: Rect| -> bool {
            a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
        };
        let short_gizmo_label = |id: &str, fallback: &str| -> String {
            match id {
                "minimap" => "Minimap",
                "hud" => "HUD Layer",
                "hud_wanted" => "Wanted",
                "hud_help_tips" => "Help Tips",
                "hud_money" => "Wallet & Bank",
                "hud_weapon" => "Weapon & Ammo",
                "hud_prompts" => "Prompts",
                "hud_calls" => "Calls",
                "hud_sms" => "SMS & Feed",
                "vehicle_panel" => "Vehicle Panel",
                "radio_panel" => "Radio Tuner",
                "weapon_panel" => "Weapon Hotbar",
                _ => fallback,
            }
            .to_owned()
        };
        let mut placed_labels: Vec<Rect> = vec![dock_rect];
        let gr = theme.corner_radius.min(3.0);

        for (idx, rect, handle, is_sel, hovered_box, hovered_handle) in draw_order {
            let elem = &packs.active_pack().layout.elements[idx];
            let fill = if !elem.visible {
                theme.danger.with_alpha(0.14)
            } else if is_sel {
                theme.accent.with_alpha(0.20)
            } else if hovered_box {
                theme.accent.with_alpha(0.12)
            } else {
                theme.surface_bg.with_alpha(0.22)
            };
            let border = if !elem.visible {
                theme.danger
            } else if is_sel {
                crate::ui_kit::BONE
            } else if hovered_box {
                theme.accent
            } else {
                theme.surface_border.with_alpha(0.55)
            };

            if !elem.is_vital() || is_sel || hovered_box || hovered_handle || !elem.visible {
                surface.rect(rect.x, rect.y, rect.w, rect.h, fill.to_array(), gr);
                surface.outline(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    border.to_array(),
                    gr,
                    if is_sel { 2.0 } else { 1.0 },
                );
            }

            if elem.is_vital() {
                if is_sel {
                    let badge = format!(
                        "{}  ({:.0}% | {:+.0}%, {:+.0}%)",
                        elem.label,
                        elem.scale * 100.0,
                        elem.offset_x * 100.0,
                        elem.offset_y * 100.0
                    );
                    let meas_w = surface
                        .measure(&badge, crate::ui_kit::body_scale(surface, 12.0))
                        .0;
                    let badge_w = (meas_w + 16.0).min(sw - 16.0);
                    let badge_h = 22.0;
                    let br = Rect::new(rect.x + rect.w + 6.0, rect.y - 4.0, badge_w, badge_h);
                    surface.rect(br.x, br.y, br.w, br.h, theme.surface_bg.with_alpha(0.95).to_array(), gr);
                    surface.outline(br.x, br.y, br.w, br.h, crate::ui_kit::BONE.to_array(), gr, 1.0);
                    crate::ui_kit::body(
                        surface,
                        Rect::new(br.x + 8.0, br.y, (br.w - 16.0).max(0.0), br.h),
                        &badge,
                        12.0,
                        crate::ui_kit::BONE,
                        0,
                    );
                }
            } else if is_sel {
                let badge = format!(
                    "{}  ({:.0}% | {:+.0}%, {:+.0}%)",
                    elem.label,
                    elem.scale * 100.0,
                    elem.offset_x * 100.0,
                    elem.offset_y * 100.0
                );
                let meas_w = surface
                    .measure(&badge, crate::ui_kit::body_scale(surface, 12.0))
                    .0;
                let badge_w = (meas_w + 16.0).min(sw - 16.0);
                let badge_h = 22.0;
                let bx = (rect.x + 4.0).clamp(8.0, (sw - badge_w - 8.0).max(8.0));
                let by = if rect.y + badge_h + 24.0 <= sh {
                    rect.y + 4.0
                } else {
                    (rect.y - badge_h - 4.0).max(8.0)
                };
                let br = Rect::new(bx, by, badge_w, badge_h);
                surface.rect(br.x, br.y, br.w, br.h, theme.surface_bg.with_alpha(0.95).to_array(), gr);
                surface.outline(br.x, br.y, br.w, br.h, crate::ui_kit::BONE.to_array(), gr, 1.0);
                crate::ui_kit::body(
                    surface,
                    Rect::new(br.x + 8.0, br.y, (br.w - 16.0).max(0.0), br.h),
                    &badge,
                    12.0,
                    crate::ui_kit::BONE,
                    0,
                );
                placed_labels.push(br);
            } else {
                let mut text = short_gizmo_label(&elem.id, &elem.label);
                if !elem.visible {
                    text.push_str(" [OFF]");
                }
                let meas_w = surface
                    .measure(&text, crate::ui_kit::body_scale(surface, 12.0))
                    .0;
                let badge_w = (meas_w + 14.0).min((rect.w - 8.0).max(32.0));
                let badge_h = 20.0_f32.min((rect.h - 4.0).max(16.0));
                let candidates = [
                    Rect::new(rect.x + 4.0, rect.y + 4.0, badge_w, badge_h),
                    Rect::new(rect.x + rect.w - badge_w - 4.0, rect.y + 4.0, badge_w, badge_h),
                    Rect::new(rect.x + 4.0, rect.y + rect.h - badge_h - 4.0, badge_w, badge_h),
                    Rect::new(rect.x + 4.0, (rect.y + 28.0).min(rect.y + rect.h - badge_h - 2.0), badge_w, badge_h),
                ];
                let chosen = candidates
                    .into_iter()
                    .find(|&cand| !placed_labels.iter().any(|&p| rects_overlap(cand, p)))
                    .unwrap_or(candidates[0]);
                surface.rect(
                    chosen.x,
                    chosen.y,
                    chosen.w,
                    chosen.h,
                    theme.surface_bg.with_alpha(0.88).to_array(),
                    gr,
                );
                crate::ui_kit::body(
                    surface,
                    Rect::new(chosen.x + 7.0, chosen.y, (chosen.w - 14.0).max(0.0), chosen.h),
                    &text,
                    12.0,
                    theme.text_primary,
                    0,
                );
                placed_labels.push(chosen);
            }

            if is_sel || hovered_box || hovered_handle {
                let h_col = if hovered_handle || matches!(self.drag, DragMode::ResizeElement(i) | DragMode::ResizeMinimap { idx: i, .. } if i == idx) {
                    crate::ui_kit::BONE
                } else {
                    theme.text_muted
                };
                surface.rect(handle.x, handle.y, handle.w, handle.h, h_col.with_alpha(0.90).to_array(), 0.0);
            }
        }

        // 3. Draw Inspector Dock.
        let pack_title = {
            let p = packs.active_pack();
            if p.dirty {
                format!("{}*", p.manifest.name)
            } else {
                p.manifest.name.clone()
            }
        };
        let title = pack_title.replace('—', "–");
        let title = crate::ui_kit::ellipsize(&title, dock_rect.w * 0.5, |s| surface.measure(s, 0.78).0);
        draw_panel_shell(surface, fonts, dock_rect, "VIUI STUDIO", &title, &theme);

        // Titlebar drag zone.
        let titlebar = Rect::new(dock_rect.x, dock_rect.y, dock_rect.w, 38.0);
        if pointer.left_pressed && titlebar.contains(pointer.x, pointer.y) && self.drag == DragMode::None {
            self.drag = DragMode::MoveDock;
        }

        // Top quick-action strip: tabs + Vehicle Panel + Close.
        let content_x = dock_rect.x + 14.0;
        let content_w = dock_rect.w - 28.0;
        let tab_y = dock_rect.y + 48.0;
        let tab_w = (content_w - 12.0) / 3.0;
        for (i, (tab, label)) in [
            (EditorTab::Layout, "LAYOUT"),
            (EditorTab::Theme, "THEME"),
            (EditorTab::Packs, "PACKS"),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::new(content_x + i as f32 * (tab_w + 6.0), tab_y, tab_w, 28.0);
            let hov = r.contains(pointer.x, pointer.y);
            let active = self.tab == tab;
            if active {
                surface.rect(r.x, r.y, r.w, r.h, crate::ui_kit::BONE.to_array(), 0.0);
                surface.rect(r.x, r.y + r.h - 2.0, r.w, 2.0, theme.accent.to_array(), 0.0);
            } else {
                surface.rect(
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    if hov { crate::ui_kit::wash(&theme) } else { theme.surface_alt.with_alpha(0.6) }.to_array(),
                    0.0,
                );
                surface.outline(r.x, r.y, r.w, r.h, theme.surface_border.to_array(), 0.0, 1.0);
            }
            crate::ui_kit::body(
                surface,
                r,
                label,
                13.0,
                if active { theme.surface_bg } else { theme.text_primary },
                1,
            );
            if pointer.left_pressed && hov {
                self.tab = tab;
            }
        }

        let body_y = tab_y + 38.0;
        let footer_y = dock_rect.y + dock_rect.h - 66.0;
        let body_bottom = footer_y - 8.0;
        match self.tab {
            EditorTab::Layout => {
                self.render_layout_tab(
                    surface,
                    pointer,
                    packs,
                    discovered_movies,
                    &theme,
                    content_x,
                    body_y,
                    content_w,
                    body_bottom,
                    &mut out,
                );
            }
            EditorTab::Theme => {
                self.render_theme_tab(
                    surface,
                    pointer,
                    packs,
                    &theme,
                    content_x,
                    body_y,
                    content_w,
                    body_bottom,
                    &mut out,
                );
            }
            EditorTab::Packs => {
                self.render_packs_tab(
                    surface,
                    pointer,
                    packs,
                    &theme,
                    content_x,
                    body_y,
                    content_w,
                    body_bottom,
                    &mut out,
                );
            }
        }

        // Bottom persistent action footer: Vehicle Panel | Save | Close
        surface.line(
            content_x,
            body_bottom,
            content_x + content_w,
            body_bottom,
            theme.surface_border.with_alpha(0.7).to_array(),
            1.0,
        );
        let btn_w = (content_w - 12.0) / 3.0;
        let veh_btn = Rect::new(content_x, footer_y, btn_w, 30.0);
        let save_btn = Rect::new(content_x + btn_w + 6.0, footer_y, btn_w, 30.0);
        let close_btn = Rect::new(content_x + (btn_w + 6.0) * 2.0, footer_y, btn_w, 30.0);

        let veh_hov = veh_btn.contains(pointer.x, pointer.y);
        let save_hov = save_btn.contains(pointer.x, pointer.y);
        let close_hov = close_btn.contains(pointer.x, pointer.y);

        draw_button(
            surface,
            veh_btn,
            if vehicle_panel_open { "Veh: ON" } else { "Veh Panel" },
            vehicle_panel_open,
            veh_hov,
            true,
            &theme,
        );
        draw_button(
            surface,
            save_btn,
            "Save Pack",
            packs.active_pack().dirty,
            save_hov,
            true,
            &theme,
        );
        draw_button(surface, close_btn, "Close", false, close_hov, true, &theme);

        if pointer.left_pressed {
            if veh_hov {
                out.toggle_vehicle_panel = true;
            } else if save_hov {
                match packs.save_active_pack() {
                    Ok(dir) => {
                        let msg = format!("Saved pack -> {}", dir.display());
                        self.status_line = msg.clone();
                        out.toast = Some(msg);
                    }
                    Err(e) => {
                        self.status_line = format!("Save failed: {e}");
                    }
                }
            } else if close_hov {
                out.close_editor = true;
            }
        }

        // Status line at very bottom of dock.
        crate::ui_kit::body(
            surface,
            Rect::new(content_x, dock_rect.y + dock_rect.h - 28.0, content_w, 20.0),
            &self.status_line,
            12.0,
            theme.text_muted,
            0,
        );

        // Subtle themed cursor ring so the user always sees exact drag point.
        draw_editor_cursor(surface, pointer.x, pointer.y, &theme);

        out
    }

    #[allow(clippy::too_many_arguments)]
    fn render_layout_tab(
        &mut self,
        surface: &Overlay,
        pointer: PointerFrame,
        packs: &mut PackManager,
        discovered_movies: &[u32],
        theme: &ResolvedTheme,
        x: f32,
        mut y: f32,
        w: f32,
        body_bottom: f32,
        out: &mut EditorOutput,
    ) {
        let count = packs.active_pack().layout.elements.len();
        if count == 0 {
            return;
        }
        let elem = packs.active_pack().layout.elements[self.selected_elem].clone();

        // Reserve two extra rows for frame controls when the minimap is selected.
        let rows = if elem.id == "minimap" { 8.0 } else { 6.0 };
        let row_step = ((body_bottom - y) / rows).min(38.0);

        // Element selector row.
        let prev_r = Rect::new(x, y, 36.0, 28.0);
        let next_r = Rect::new(x + w - 36.0, y, 36.0, 28.0);
        let mid_r = Rect::new(x + 42.0, y, w - 84.0, 28.0);
        draw_button(surface, prev_r, "<", false, prev_r.contains(pointer.x, pointer.y), count > 1, theme);
        surface.rect(mid_r.x, mid_r.y, mid_r.w, mid_r.h, theme.surface_alt.to_array(), theme.corner_radius.min(2.0));
        surface.outline(mid_r.x, mid_r.y, mid_r.w, mid_r.h, theme.surface_border.to_array(), theme.corner_radius.min(2.0), 1.0);
        crate::ui_kit::body(surface, mid_r, &elem.label, 13.0, theme.text_primary, 1);
        draw_button(surface, next_r, ">", false, next_r.contains(pointer.x, pointer.y), count > 1, theme);
        if pointer.left_pressed {
            if prev_r.contains(pointer.x, pointer.y) {
                self.selected_elem = if self.selected_elem == 0 { count - 1 } else { self.selected_elem - 1 };
            } else if next_r.contains(pointer.x, pointer.y) {
                self.selected_elem = (self.selected_elem + 1) % count;
            }
        }
        y += row_step;

        // Visible + Snap Grid toggles.
        let half_w = (w - 8.0) * 0.5;
        let vis_r = Rect::new(x, y, half_w, 30.0);
        let snap_r = Rect::new(x + half_w + 8.0, y, half_w, 30.0);
        let snap_on = packs.active_pack().layout.snap_enabled;
        draw_button(
            surface,
            vis_r,
            if elem.visible { "Visible: ON" } else { "Visible: OFF" },
            elem.visible,
            vis_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        draw_button(
            surface,
            snap_r,
            if snap_on { "Snap Grid: ON" } else { "Snap Grid: OFF" },
            snap_on,
            snap_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        if pointer.left_pressed {
            if vis_r.contains(pointer.x, pointer.y) {
                packs.active_pack_mut().layout.elements[self.selected_elem].visible = !elem.visible;
                out.pack_changed = true;
            } else if snap_r.contains(pointer.x, pointer.y) {
                packs.active_pack_mut().layout.snap_enabled = !snap_on;
                out.pack_changed = true;
            }
        }
        y += row_step;

        // Per-element Background + Global All HUD BG toggles.
        let bg_r = Rect::new(x, y, half_w, 28.0);
        let all_bg_r = Rect::new(x + half_w + 8.0, y, half_w, 28.0);
        let hud_bg_default = packs.active_pack().theme.hud_widget_backgrounds;
        let elem_bg_on = elem.effective_background(hud_bg_default);
        draw_button(
            surface,
            bg_r,
            if elem_bg_on { "Background: ON" } else { "Background: OFF" },
            elem_bg_on,
            bg_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        draw_button(
            surface,
            all_bg_r,
            if hud_bg_default { "All HUD BG: ON" } else { "All HUD BG: OFF" },
            hud_bg_default,
            all_bg_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        if pointer.left_pressed {
            if bg_r.contains(pointer.x, pointer.y) {
                packs.active_pack_mut().layout.elements[self.selected_elem].show_background =
                    Some(!elem_bg_on);
                out.pack_changed = true;
            } else if all_bg_r.contains(pointer.x, pointer.y) {
                let pack = packs.active_pack_mut();
                pack.theme.hud_widget_backgrounds = !hud_bg_default;
                pack.layout.clear_hud_background_overrides();
                out.pack_changed = true;
            }
        }
        y += row_step;

        // Scale slider.
        let scale_r = Rect::new(x, y, w, 32.0);
        let norm = ((elem.scale - 0.45) / (2.0 - 0.45)).clamp(0.0, 1.0);
        let hov_scale = scale_r.contains(pointer.x, pointer.y);
        draw_slider(
            surface,
            scale_r,
            "Element Scale",
            &format!("{:.0}%", elem.scale * 100.0),
            norm,
            hov_scale,
            theme.accent,
            theme,
        );
        if let Some(new_norm) = self.handle_slider(pointer, scale_r, SliderKind::ElementScale) {
            packs.active_pack_mut().layout.elements[self.selected_elem].scale =
                0.45 + new_norm * (2.0 - 0.45);
            out.pack_changed = true;
        }
        y += row_step;

        // Anchor cycle + Reset Selected + Reset All.
        let anchor_r = Rect::new(x, y, w, 28.0);
        draw_button(
            surface,
            anchor_r,
            &format!("Anchor: {}", elem.anchor.label()),
            false,
            anchor_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        if pointer.left_pressed && anchor_r.contains(pointer.x, pointer.y) {
            let next = elem.anchor.next();
            packs.active_pack_mut().layout.elements[self.selected_elem].anchor = next;
            out.pack_changed = true;
        }
        y += row_step;

        let reset_sel_r = Rect::new(x, y, half_w, 28.0);
        let reset_all_r = Rect::new(x + half_w + 8.0, y, half_w, 28.0);
        draw_button(
            surface,
            reset_sel_r,
            "Reset Selected",
            false,
            reset_sel_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        draw_button(
            surface,
            reset_all_r,
            "Reset All HUD",
            false,
            reset_all_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        if pointer.left_pressed {
            if reset_sel_r.contains(pointer.x, pointer.y) {
                packs.active_pack_mut().layout.elements[self.selected_elem].reset_transform();
                out.pack_changed = true;
            } else if reset_all_r.contains(pointer.x, pointer.y) {
                packs.active_pack_mut().layout.reset_all();
                out.pack_changed = true;
            }
        }
        y += row_step;

        if elem.id == "minimap" {
            draw_map_frame_button(
                surface,
                pointer,
                Rect::new(x, y, w, 28.0),
                packs,
                theme,
                out,
            );
            y += row_step;
            let frame = theme.minimap_frame;
            let slider_w = (w - 16.0) * 0.5;
            for (sx, label, kind, value, min, max) in [
                (
                    x,
                    "Thickness",
                    SliderKind::MinimapThickness,
                    frame.thickness,
                    1.0,
                    8.0,
                ),
                (
                    x + slider_w + 16.0,
                    "Padding",
                    SliderKind::MinimapPadding,
                    frame.padding,
                    -6.0,
                    12.0,
                ),
            ] {
                let r = Rect::new(sx, y, slider_w, 30.0);
                draw_slider(
                    surface,
                    r,
                    label,
                    &format!("{value:.1} px"),
                    (value - min) / (max - min),
                    r.contains(pointer.x, pointer.y),
                    theme.accent,
                    theme,
                );
                if let Some(norm) = self.handle_slider(pointer, r, kind) {
                    let cfg = &mut packs.active_pack_mut().theme.minimap_frame;
                    let px = min + norm * (max - min);
                    if kind == SliderKind::MinimapThickness {
                        cfg.thickness = px;
                    } else {
                        cfg.padding = px;
                    }
                    out.pack_changed = true;
                }
            }
            y += row_step;
        }

        // Keep the optional readout clear of the fixed footer on short surfaces.
        let _ = discovered_movies;
        if y + 18.0 > body_bottom {
            return;
        }
        crate::ui_kit::body(
            surface,
            Rect::new(x, y, w, 18.0),
            &format!(
                "Offset X: {:+.1}%   Offset Y: {:+.1}%",
                elem.offset_x * 100.0,
                elem.offset_y * 100.0
            ),
            12.5,
            theme.text_muted,
            0,
        );
        y += 22.0;
        if y + 18.0 > body_bottom {
            return;
        }
        crate::ui_kit::body(
            surface,
            Rect::new(x, y, w, 18.0),
            "Drag to move; corner to resize.",
            12.5,
            theme.text_muted,
            0,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_theme_tab(
        &mut self,
        surface: &Overlay,
        pointer: PointerFrame,
        packs: &mut PackManager,
        theme: &ResolvedTheme,
        x: f32,
        mut y: f32,
        w: f32,
        body_bottom: f32,
        out: &mut EditorOutput,
    ) {
        let compact_rgb = body_bottom - y < 364.0;
        let compact_tint = body_bottom - y < 296.0;
        // Row 1: Native fwui tint toggle | Global HUD widget backgrounds toggle.
        let half_w = (w - 8.0) * 0.5;
        let tint_btn = Rect::new(x, y, half_w, 28.0);
        let hud_bg_btn = Rect::new(x + half_w + 8.0, y, half_w, 28.0);
        draw_button(
            surface,
            tint_btn,
            if theme.fwui_tint_enabled {
                "fwui Tint: ON"
            } else {
                "fwui Tint: OFF"
            },
            theme.fwui_tint_enabled,
            tint_btn.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        draw_button(
            surface,
            hud_bg_btn,
            if theme.hud_widget_backgrounds {
                "HUD BG: ON"
            } else {
                "HUD BG: OFF"
            },
            theme.hud_widget_backgrounds,
            hud_bg_btn.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        if pointer.left_pressed {
            if tint_btn.contains(pointer.x, pointer.y) {
                let next = !theme.fwui_tint_enabled;
                packs.active_pack_mut().theme.fwui_tint_enabled = next;
                out.pack_changed = true;
            } else if hud_bg_btn.contains(pointer.x, pointer.y) {
                let pack = packs.active_pack_mut();
                pack.theme.hud_widget_backgrounds = !theme.hud_widget_backgrounds;
                pack.layout.clear_hud_background_overrides();
                out.pack_changed = true;
            }
        }
        y += 34.0;

        // Row 2: Wanted Icon Style selector.
        let wanted_btn = Rect::new(x, y, w, 28.0);
        draw_button(
            surface,
            wanted_btn,
            &format!("Wanted Icons: {}", theme.wanted_style.label()),
            theme.wanted_style.is_custom(),
            wanted_btn.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        if pointer.left_pressed && wanted_btn.contains(pointer.x, pointer.y) {
            let next = theme.wanted_style.next();
            packs.active_pack_mut().theme.wanted_style = next;
            out.pack_changed = true;
        }
        y += 34.0;

        draw_map_frame_button(
            surface,
            pointer,
            Rect::new(x, y, w, 28.0),
            packs,
            theme,
            out,
        );
        y += 34.0;

        // Accent preset swatches.
        if !compact_tint {
            surface.text(
                x,
                y,
                "Quick Accent Swatches",
                0.78,
                theme.text_muted.to_array(),
                0,
            );
            y += 20.0;
        }
        let sw_gap = 6.0;
        let sw_size = ((w - sw_gap * (ACCENT_PRESETS.len() as f32 - 1.0)) / ACCENT_PRESETS.len() as f32).min(36.0);
        for (i, (_, hex)) in ACCENT_PRESETS.iter().enumerate() {
            let r = Rect::new(x + i as f32 * (sw_size + sw_gap), y, sw_size, 26.0);
            let col = ColorRgba::from_hex(hex).unwrap_or(theme.accent);
            let selected = packs.active_pack().theme.accent.eq_ignore_ascii_case(hex);
            let hov = r.contains(pointer.x, pointer.y);
            draw_swatch(surface, r, col, selected, hov, theme);
            if pointer.left_pressed && hov {
                let t = &mut packs.active_pack_mut().theme;
                t.accent = (*hex).into();
                t.fwui_accent = (*hex).into();
                t.accent_soft = col.with_alpha(0.22).to_hex_rgba();
                out.pack_changed = true;
            }
        }
        y += 34.0;

        // Tint Strength + Corner Radius sliders.
        let tint_w = if compact_tint { half_w } else { w };
        let str_r = Rect::new(x, y, tint_w, 30.0);
        draw_slider(
            surface,
            str_r,
            if compact_tint {
                "fwui Tint"
            } else {
                "fwui Tint Strength"
            },
            &format!("{:.0}%", theme.fwui_tint_strength * 100.0),
            theme.fwui_tint_strength,
            str_r.contains(pointer.x, pointer.y),
            theme.accent,
            theme,
        );
        if let Some(v) = self.handle_slider(pointer, str_r, SliderKind::TintStrength) {
            packs.active_pack_mut().theme.fwui_tint_strength = v;
            out.pack_changed = true;
        }
        let radius_x = if compact_tint {
            x + half_w + 8.0
        } else {
            y += 34.0;
            x
        };
        let rad_r = Rect::new(radius_x, y, tint_w, 30.0);
        draw_slider(
            surface,
            rad_r,
            if compact_tint {
                "Radius"
            } else {
                "Panel Corner Radius"
            },
            &format!("{:.0} px", theme.corner_radius),
            theme.corner_radius / 24.0,
            rad_r.contains(pointer.x, pointer.y),
            theme.accent,
            theme,
        );
        if let Some(v) = self.handle_slider(pointer, rad_r, SliderKind::CornerRadius) {
            packs.active_pack_mut().theme.corner_radius = (v * 24.0).round();
            out.pack_changed = true;
        }
        y += 36.0;

        // Accent RGB sliders.
        let mut acc = theme.accent;
        let mut acc_changed = false;
        let col_w = (w - 12.0) / 3.0;
        for (i, (label, val, kind, col)) in [
            ("Accent Red", acc.r, SliderKind::AccentR, ColorRgba::new(0.95, 0.28, 0.36, 1.0)),
            ("Accent Green", acc.g, SliderKind::AccentG, ColorRgba::new(0.22, 0.88, 0.56, 1.0)),
            ("Accent Blue", acc.b, SliderKind::AccentB, ColorRgba::new(0.24, 0.62, 1.0, 1.0)),
        ].into_iter().enumerate() {
            let sr = if compact_rgb {
                Rect::new(x + i as f32 * (col_w + 6.0), y, col_w, 30.0)
            } else {
                Rect::new(x, y + i as f32 * 34.0, w, 30.0)
            };
            draw_slider(
                surface,
                sr,
                if compact_rgb {
                    label.trim_start_matches("Accent ")
                } else {
                    label
                },
                &format!("{}", (val * 255.0).round() as u8),
                val,
                sr.contains(pointer.x, pointer.y),
                col,
                theme,
            );
            if let Some(nv) = self.handle_slider(pointer, sr, kind) {
                match kind {
                    SliderKind::AccentR => acc.r = nv,
                    SliderKind::AccentG => acc.g = nv,
                    SliderKind::AccentB => acc.b = nv,
                    _ => {}
                }
                acc_changed = true;
            }
        }
        y += if compact_rgb { 34.0 } else { 3.0 * 34.0 };
        if acc_changed {
            let t = &mut packs.active_pack_mut().theme;
            t.accent = acc.with_alpha(1.0).to_hex_rgba();
            t.fwui_accent = t.accent.clone();
            t.accent_soft = acc.with_alpha(0.22).to_hex_rgba();
            out.pack_changed = true;
        }

        // Compact fwui Background Tint RGB sliders on one row.
        let mut bg = theme.fwui_bg_tint;
        let mut bg_changed = false;
        for (i, (label, val, kind, col)) in [
            ("BG R", bg.r, SliderKind::BgR, ColorRgba::new(0.95, 0.35, 0.35, 1.0)),
            ("BG G", bg.g, SliderKind::BgG, ColorRgba::new(0.32, 0.85, 0.52, 1.0)),
            ("BG B", bg.b, SliderKind::BgB, ColorRgba::new(0.32, 0.60, 0.98, 1.0)),
        ]
        .into_iter()
        .enumerate()
        {
            let sr = Rect::new(x + i as f32 * (col_w + 6.0), y + 4.0, col_w, 30.0);
            draw_slider(
                surface,
                sr,
                label,
                &format!("{}", (val * 255.0).round() as u8),
                val,
                sr.contains(pointer.x, pointer.y),
                col,
                theme,
            );
            if let Some(nv) = self.handle_slider(pointer, sr, kind) {
                match kind {
                    SliderKind::BgR => bg.r = nv,
                    SliderKind::BgG => bg.g = nv,
                    SliderKind::BgB => bg.b = nv,
                    _ => {}
                }
                bg_changed = true;
            }
        }
        if bg_changed {
            packs.active_pack_mut().theme.fwui_bg_tint = bg.with_alpha(1.0).to_hex_rgba();
            out.pack_changed = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_packs_tab(
        &mut self,
        surface: &Overlay,
        pointer: PointerFrame,
        packs: &mut PackManager,
        theme: &ResolvedTheme,
        x: f32,
        mut y: f32,
        w: f32,
        bottom: f32,
        out: &mut EditorOutput,
    ) {
        let count = packs.packs().len();
        let rows = ((bottom - y - 74.0) / 36.0).floor().max(1.0) as usize;
        let pages = count.div_ceil(rows).max(1);
        let area = Rect::new(x, y, w, bottom - y);
        let wheel = if area.contains(pointer.x, pointer.y) { pointer.wheel } else { 0 };
        self.pack_page = self.pack_page.min(pages - 1);
        for (i, label) in ["<", ">"].into_iter().enumerate() {
            let r = Rect::new(x + w - 72.0 + 38.0 * i as f32, y, 34.0, 26.0);
            let hover = r.contains(pointer.x, pointer.y);
            let enabled = if i == 0 { self.pack_page > 0 } else { self.pack_page + 1 < pages };
            draw_button(surface, r, label, false, hover, enabled, theme);
            if enabled && ((hover && pointer.left_pressed) || (if i == 0 { wheel > 0 } else { wheel < 0 })) {
                self.pack_page = if i == 0 { self.pack_page - 1 } else { self.pack_page + 1 };
            }
        }
        let title = format!("Installed packs   {} / {pages}", self.pack_page + 1);
        surface.text(x, y + 5.0, &title, 0.76, theme.text_muted.to_array(), 0);
        y += 34.0;
        let first = self.pack_page * rows;
        for i in first..(first + rows).min(count) {
            let r = Rect::new(x, y, w, 30.0);
            let hov = r.contains(pointer.x, pointer.y);
            let name = packs.packs()[i].manifest.name.replace('—', "–");
            let name = crate::ui_kit::ellipsize(&name, w - 40.0, |s| surface.measure(s, 0.84).0);
            draw_button(surface, r, &name, i == packs.active_index(), hov, true, theme);
            if pointer.left_pressed && hov && packs.select_pack(i) {
                self.status_line = format!("Switched to pack '{}'", packs.active_pack().manifest.name);
                out.pack_changed = true;
            }
            y += 36.0;
        }
        y = bottom - 36.0;
        let half_w = (w - 8.0) * 0.5;
        let export_r = Rect::new(x, y, half_w, 30.0);
        let reload_r = Rect::new(x + half_w + 8.0, y, half_w, 30.0);
        draw_button(
            surface,
            export_r,
            "Export Copy",
            false,
            export_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        draw_button(
            surface,
            reload_r,
            "Reload Disk",
            false,
            reload_r.contains(pointer.x, pointer.y),
            true,
            theme,
        );
        if pointer.left_pressed {
            if export_r.contains(pointer.x, pointer.y) {
                let new_id = format!("custom-pack-{}", self.export_counter);
                let new_name = format!("Custom Pack {}", self.export_counter);
                self.export_counter = self.export_counter.wrapping_add(1);
                match packs.export_active_as(&new_id, &new_name) {
                    Ok(dir) => {
                        let msg = format!("Exported -> {}", dir.display());
                        self.status_line = msg.clone();
                        out.toast = Some(msg);
                        out.pack_changed = true;
                    }
                    Err(e) => {
                        self.status_line = format!("Export failed: {e}");
                    }
                }
            } else if reload_r.contains(pointer.x, pointer.y) {
                packs.reload_all();
                self.status_line = "Reloaded all packs from disk.".into();
                out.pack_changed = true;
            }
        }
    }

    fn handle_slider(&mut self, pointer: PointerFrame, rect: Rect, kind: SliderKind) -> Option<f32> {
        let hit = Rect::new(rect.x - 6.0, rect.y + 10.0, rect.w + 12.0, 22.0);
        if pointer.left_pressed && hit.contains(pointer.x, pointer.y) && self.drag == DragMode::None {
            self.drag = DragMode::Slider(kind);
        }
        if self.drag == DragMode::Slider(kind) && pointer.left_down && rect.w > 1.0 {
            let norm = ((pointer.x - rect.x) / rect.w).clamp(0.0, 1.0);
            Some(norm)
        } else {
            None
        }
    }
}

fn draw_map_frame_button(
    surface: &Overlay,
    pointer: PointerFrame,
    rect: Rect,
    packs: &mut PackManager,
    theme: &ResolvedTheme,
    out: &mut EditorOutput,
) {
    let style = theme.minimap_frame.style;
    let hovered = rect.contains(pointer.x, pointer.y);
    draw_button(
        surface,
        rect,
        &format!("Map Frame: {}", style.label()),
        style.is_enabled(),
        hovered,
        true,
        theme,
    );
    if pointer.left_pressed && hovered {
        packs.active_pack_mut().theme.minimap_frame.style = style.next();
        out.pack_changed = true;
    }
}

fn draw_snap_grid(surface: &Overlay, sw: f32, sh: f32, theme: &ResolvedTheme) {
    let line_col = theme.accent.with_alpha(0.11).to_array();
    let center_col = theme.accent.with_alpha(0.28).to_array();
    let cols = 12;
    let rows = 8;
    for i in 1..cols {
        let x = sw * (i as f32 / cols as f32);
        let col = if i * 2 == cols { center_col } else { line_col };
        surface.line(x, 0.0, x, sh, col, 1.0);
    }
    for j in 1..rows {
        let y = sh * (j as f32 / rows as f32);
        let col = if j * 2 == rows { center_col } else { line_col };
        surface.line(0.0, y, sw, y, col, 1.0);
    }
}

fn minimap_drag_scale(start: f32, [w, h]: [f32; 2], [dx, dy]: [f32; 2]) -> f32 {
    // The corner moves half the size change because radar scales around its center.
    (start + dx / w + dy / h).clamp(0.45, 2.0)
}

fn editor_gizmo_rect(
    elem: &HudElementLayout,
    live_minimap_rect: Option<Rect>,
    sw: f32,
    sh: f32,
) -> Rect {
    if elem.id == "minimap" && elem.visible && let Some(live) = live_minimap_rect {
        // The target already includes the current offset and scale.
        return live;
    }
    Rect::from_array(elem.screen_rect_px(sw, sh))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::HudLayout;

    #[test]
    fn minimap_resize_tracks_corner_from_captured_size() {
        let temp = crate::test_support::TempDir::uncreated("viui_resize");
        let root = temp.path().to_path_buf();
        let mut packs = PackManager::new(root);
        let surface = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        for [w, h] in [[240., 180.], [480., 300.]] {
            let mut editor = HudThemeEditor { open: true, ..Default::default() };
            let elem = packs.active_pack_mut().layout.elements.iter_mut().find(|e| e.id == "minimap").unwrap();
            elem.scale = 1.5;
            elem.visible = true;
            let rect = Rect::new(40., 380., w, h);
            for delta in [0., 0.1, 0.2, -0.1] {
                let pointer = PointerFrame {
                    x: rect.x + w - 5. + w * delta / 3.,
                    y: rect.y + h - 5. + h * delta / 3.,
                    left_pressed: delta == 0., left_down: true, ..Default::default()
                };
                // Only the initial frame has a live sample.
                editor.render_and_interact(&surface, &mut fonts, pointer, &mut packs, &[], false,
                    pointer.left_pressed.then_some(rect));
                let scale = packs.active_pack().layout.find("minimap").unwrap().scale;
                assert!((scale - 1.5 - delta).abs() < 1e-5, "{scale} at {delta}");
            }
        }
    }

    #[test]
    fn packs_tab_can_select_beyond_the_first_page_and_return_to_editorial() {
        let temp = crate::test_support::TempDir::uncreated("viui_editor_paging");
        let root = temp.path().to_path_buf();
        let mut packs = PackManager::new(root);
        for extra in ["f-pack", "g-pack", "h-pack", "z-extra"] {
            packs.export_active_as(extra, extra).unwrap();
        }
        let editorial_idx = packs.packs().iter().position(|p| p.manifest.id == "editorial").unwrap();
        assert!(packs.select_pack(editorial_idx));
        let mut editor = HudThemeEditor::default();
        let ov = crate::svg_atlas::tests::test_overlay();
        let mut render = |wheel, click, packs: &mut PackManager| {
            let p = PointerFrame { x: 50., y: 51., wheel, left_pressed: click, ..Default::default() };
            let mut out = EditorOutput::default();
            let theme = packs.active_pack().theme.resolve();
            editor.render_packs_tab(&ov, p, packs, &theme, 0., 0., 320., 392., &mut out);
            out.pack_changed
        };
        assert!(!render(-1, false, &mut packs));
        assert!(render(0, true, &mut packs));
        assert_eq!(packs.active_pack().manifest.id, "z-extra");
        assert!(!render(1, false, &mut packs));
        assert!(render(0, true, &mut packs));
        assert_eq!(packs.active_pack().manifest.id, "editorial");
    }

    #[test]
    fn visible_minimap_uses_transformed_target_once() {
        let mut elem = HudLayout::default().find("minimap").unwrap().clone();
        elem.visible = true;
        elem.offset_x = 0.06;
        elem.scale = 1.25;
        for (sw, sh) in [(3440.0, 1440.0), (2560.0, 1440.0), (1280.0, 720.0)] {
            let live = Rect::new(0.09 * sw, 0.65 * sh, 0.3 * sh, 0.25 * sh);
            assert_ne!(live, Rect::from_array(elem.screen_rect_px(sw, sh)));
            assert_eq!(editor_gizmo_rect(&elem, Some(live), sw, sh), live);
        }
    }

    #[test]
    fn hidden_missing_and_unrelated_targets_use_layout_bounds() {
        let layout = HudLayout::default();
        let (sw, sh) = (3440.0, 1440.0);
        let live = Some(Rect::new(112.0, 980.0, 420.0, 350.0));
        for (id, visible, target) in [
            ("minimap", false, live),
            ("minimap", true, None),
            ("hud_money", true, live),
            ("hud_money", false, live),
        ] {
            let mut elem = layout.find(id).unwrap().clone();
            elem.visible = visible;
            assert_eq!(
                editor_gizmo_rect(&elem, target, sw, sh),
                Rect::from_array(elem.screen_rect_px(sw, sh)),
                "{id} visible={visible}"
            );
        }
    }
}
