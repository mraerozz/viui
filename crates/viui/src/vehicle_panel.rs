//! Minimal Interactive Vehicle Control Panel (`Shift+F9`).
//!
//! Proves VIUI's widget toolkit, `HoldWheel` input mode (keeps driving alive while clicking
//! buttons), theme styling, HUD layout integration, and live 1.0.2.1 vehicle native state control.

use pengvin_mod::overlay::Overlay;

use crate::input::PointerFrame;
use crate::layout::HudLayout;
use crate::render::{CustomFontCache, Rect, draw_panel_shell_ex};
use crate::state::{DOOR_LABELS, VehicleCommand, VehicleSnapshot};
use crate::theme::ResolvedTheme;
use crate::ui_kit::{BONE, body, disabled, draw_hairline, draw_setting_row, draw_shortcut, draw_toggle};

pub struct VehicleControlPanel {
    pub open: bool,
}

impl Default for VehicleControlPanel {
    fn default() -> Self {
        Self { open: false }
    }
}

impl VehicleControlPanel {
    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn render_and_interact(
        &mut self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        layout: &HudLayout,
        theme: &ResolvedTheme,
        vehicle: &VehicleSnapshot,
        interactive: bool,
    ) -> Option<VehicleCommand> {
        if !self.open {
            return None;
        }

        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);

        let rect = if let Some(elem) = layout.find("vehicle_panel") {
            if !elem.visible {
                return None;
            }
            Rect::from_array(elem.screen_rect_px(sw, sh))
        } else {
            Rect::new(sw - 310.0, sh * 0.25, 296.0, 326.0)
        };

        let status = if vehicle.in_vehicle {
            "LIVE"
        } else {
            "ON FOOT"
        };
        let show_bg = layout
            .find("vehicle_panel")
            .is_none_or(|e| e.effective_background(theme.hud_widget_backgrounds));
        draw_panel_shell_ex(surface, fonts, rect, "VEHICLE CONTROLS", status, theme, show_bg);

        let pad = 12.0;
        let inner_x = rect.x + pad;
        let inner_w = (rect.w - pad * 2.0).max(120.0);
        let y = rect.y + 46.0;

        if !vehicle.in_vehicle {
            let mid_y = rect.y + rect.h * 0.44;
            draw_hairline(surface, inner_x, mid_y - 24.0, inner_w, theme);
            body(
                surface,
                Rect::new(inner_x, mid_y - 12.0, inner_w, 26.0),
                "Enter a vehicle to control doors,",
                13.5,
                theme.text_muted,
                1,
            );
            body(
                surface,
                Rect::new(inner_x, mid_y + 12.0, inner_w, 26.0),
                "lights & engine.",
                13.5,
                theme.text_muted,
                1,
            );
            draw_hairline(surface, inner_x, mid_y + 48.0, inner_w, theme);
            draw_shortcut(
                surface,
                Rect::new(inner_x, rect.y + rect.h - 40.0, inner_w, 28.0),
                1.0,
                theme,
                ("Shift+F9", "", "Toggle Panel"),
            );
            return None;
        }

        let lights_val = match vehicle.headlight_state {
            1 => "Low",
            2 => "High",
            _ => "Off",
        };
        let roof_down = vehicle.roof_state == 1 || vehicle.roof_state == 2;
        let roof_val = if !vehicle.is_convertible {
            "N/A"
        } else if roof_down {
            "Down"
        } else {
            "Up"
        };

        enum RowState<'a> {
            Toggle(bool),
            Value(&'a str),
        }
        let items: [(&str, RowState<'_>, bool, VehicleCommand); 14] = [
            ("Engine", RowState::Toggle(vehicle.engine_running), true, VehicleCommand::ToggleEngine),
            ("Lights", RowState::Value(lights_val), true, VehicleCommand::CycleHeadlights),
            ("Left Blinker", RowState::Toggle(vehicle.left_blinker_on), true, VehicleCommand::ToggleLeftBlinker),
            ("Right Blinker", RowState::Toggle(vehicle.right_blinker_on), true, VehicleCommand::ToggleRightBlinker),
            ("Hazards", RowState::Toggle(vehicle.hazards_on), true, VehicleCommand::ToggleHazards),
            ("Door Locks", RowState::Toggle(vehicle.doors_locked), true, VehicleCommand::ToggleLocks),
            (DOOR_LABELS[4], RowState::Toggle(vehicle.door_open[4]), true, VehicleCommand::ToggleDoor(4)),
            (DOOR_LABELS[5], RowState::Toggle(vehicle.door_open[5]), true, VehicleCommand::ToggleDoor(5)),
            (DOOR_LABELS[0], RowState::Toggle(vehicle.door_open[0]), true, VehicleCommand::ToggleDoor(0)),
            (DOOR_LABELS[2], RowState::Toggle(vehicle.door_open[2]), true, VehicleCommand::ToggleDoor(2)),
            (DOOR_LABELS[1], RowState::Toggle(vehicle.door_open[1]), true, VehicleCommand::ToggleDoor(1)),
            (DOOR_LABELS[3], RowState::Toggle(vehicle.door_open[3]), true, VehicleCommand::ToggleDoor(3)),
            (
                "Close All",
                RowState::Value(if vehicle.door_open.iter().any(|&o| o) { "Open" } else { "Shut" }),
                true,
                VehicleCommand::CloseAllDoors,
            ),
            ("Roof", RowState::Value(roof_val), vehicle.is_convertible, VehicleCommand::ToggleRoof),
        ];

        let cols = 2;
        let rows = items.len().div_ceil(cols);
        let gap = 10.0;
        let col_w = (inner_w - gap) * 0.5;
        let avail_h = (rect.y + rect.h - 38.0 - y).max(160.0);
        let row_h = ((avail_h - 2.0 * (rows as f32 - 1.0)) / rows as f32).clamp(26.0, 38.0);

        let mut clicked = None;
        for (i, (label, state, enabled, cmd)) in items.into_iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let bx = inner_x + col as f32 * (col_w + gap);
            let by = y + row as f32 * (row_h + 2.0);
            let r = Rect::new(bx, by, col_w, row_h);
            let hovered = interactive && enabled && r.contains(pointer.x, pointer.y);
            let active = matches!(state, RowState::Toggle(true))
                || (matches!(state, RowState::Value(v) if v != "Off" && v != "N/A" && v != "Shut" && v != "Up"));
            draw_setting_row(surface, r, active, hovered);
            draw_hairline(surface, r.x, r.y + r.h, r.w, theme);
            let ink = if !enabled {
                disabled(theme)
            } else if active {
                BONE
            } else {
                theme.text_primary
            };
            body(
                surface,
                Rect::new(r.x + 8.0, r.y, (r.w - 52.0).max(20.0), r.h),
                label,
                13.0,
                ink,
                0,
            );
            match state {
                RowState::Toggle(on) => {
                    draw_toggle(surface, Rect::new(r.x, r.y, r.w - 6.0, r.h), 0.9, on, enabled, theme);
                }
                RowState::Value(val) => {
                    body(
                        surface,
                        Rect::new(r.x + r.w - 48.0, r.y, 42.0, r.h),
                        val,
                        12.5,
                        if !enabled {
                            disabled(theme)
                        } else if active {
                            theme.accent
                        } else {
                            theme.text_muted
                        },
                        2,
                    );
                }
            }
            if interactive && enabled && pointer.left_pressed && hovered {
                clicked = Some(cmd);
            }
        }
        draw_shortcut(
            surface,
            Rect::new(inner_x, rect.y + rect.h - 32.0, inner_w, 26.0),
            0.92,
            theme,
            ("Shift+F9", "", "Toggle Panel"),
        );

        clicked
    }
}
