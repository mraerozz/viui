//! Minimal Interactive Vehicle Control Panel (`Shift+F9`).
//!
//! Proves VIUI's widget toolkit, `HoldWheel` input mode (keeps driving alive while clicking
//! buttons), theme styling, HUD layout integration, and live 1.0.2.1 vehicle native state control.

use pengvin_mod::overlay::Overlay;

use crate::input::PointerFrame;
use crate::layout::HudLayout;
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell_ex};
use crate::state::{DOOR_LABELS, VehicleCommand, VehicleSnapshot};
use crate::theme::ResolvedTheme;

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
            "LIVE  [Shift+F9]"
        } else {
            "ON FOOT  [Shift+F9]"
        };
        let show_bg = layout
            .find("vehicle_panel")
            .is_none_or(|e| e.effective_background(theme.hud_widget_backgrounds));
        draw_panel_shell_ex(surface, fonts, rect, "VEHICLE CONTROLS", status, theme, show_bg);

        let pad = 12.0;
        let inner_x = rect.x + pad;
        let inner_w = (rect.w - pad * 2.0).max(120.0);
        let y = rect.y + 48.0;

        if !vehicle.in_vehicle {
            surface.text(
                inner_x + inner_w * 0.5,
                rect.y + rect.h * 0.48,
                "Enter a vehicle to control doors, lights & engine.",
                0.80,
                theme.text_muted.to_array(),
                1,
            );
            return None;
        }

        let lights_label = match vehicle.headlight_state {
            1 => "Lights: Low",
            2 => "Lights: High",
            _ => "Lights: Off",
        };
        let roof_down = vehicle.roof_state == 1 || vehicle.roof_state == 2;
        let roof_label = if !vehicle.is_convertible {
            "Roof: N/A"
        } else if roof_down {
            "Roof: Down"
        } else {
            "Roof: Up"
        };

        let items: [(&str, bool, bool, VehicleCommand); 14] = [
            (
                if vehicle.engine_running { "Engine: ON" } else { "Engine: OFF" },
                vehicle.engine_running,
                true,
                VehicleCommand::ToggleEngine,
            ),
            (
                lights_label,
                vehicle.headlight_state > 0,
                true,
                VehicleCommand::CycleHeadlights,
            ),
            (
                if vehicle.left_blinker_on { "< Left: ON" } else { "< Left Blinker" },
                vehicle.left_blinker_on,
                true,
                VehicleCommand::ToggleLeftBlinker,
            ),
            (
                if vehicle.right_blinker_on { "Right: ON >" } else { "Right Blinker >" },
                vehicle.right_blinker_on,
                true,
                VehicleCommand::ToggleRightBlinker,
            ),
            (
                if vehicle.hazards_on { "Hazards: ON" } else { "Hazards: OFF" },
                vehicle.hazards_on,
                true,
                VehicleCommand::ToggleHazards,
            ),
            (
                if vehicle.doors_locked { "Doors: Locked" } else { "Doors: Open" },
                vehicle.doors_locked,
                true,
                VehicleCommand::ToggleLocks,
            ),
            (
                DOOR_LABELS[4],
                vehicle.door_open[4],
                true,
                VehicleCommand::ToggleDoor(4),
            ),
            (
                DOOR_LABELS[5],
                vehicle.door_open[5],
                true,
                VehicleCommand::ToggleDoor(5),
            ),
            (
                DOOR_LABELS[0],
                vehicle.door_open[0],
                true,
                VehicleCommand::ToggleDoor(0),
            ),
            (
                DOOR_LABELS[2],
                vehicle.door_open[2],
                true,
                VehicleCommand::ToggleDoor(2),
            ),
            (
                DOOR_LABELS[1],
                vehicle.door_open[1],
                true,
                VehicleCommand::ToggleDoor(1),
            ),
            (
                DOOR_LABELS[3],
                vehicle.door_open[3],
                true,
                VehicleCommand::ToggleDoor(3),
            ),
            (
                "Close All",
                vehicle.door_open.iter().any(|&open| open),
                true,
                VehicleCommand::CloseAllDoors,
            ),
            (
                roof_label,
                vehicle.is_convertible && roof_down,
                vehicle.is_convertible,
                VehicleCommand::ToggleRoof,
            ),
        ];

        let cols = 2;
        let rows = (items.len() + 1) / cols;
        let gap = 6.0;
        let btn_w = (inner_w - gap) * 0.5;
        let avail_h = (rect.y + rect.h - 14.0 - y).max(160.0);
        let btn_h = ((avail_h - gap * (rows as f32 - 1.0)) / rows as f32).clamp(24.0, 42.0);

        let mut clicked = None;
        for (i, (label, active, enabled, cmd)) in items.into_iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let bx = inner_x + col as f32 * (btn_w + gap);
            let by = y + row as f32 * (btn_h + gap);
            let r = Rect::new(bx, by, btn_w, btn_h);
            let hovered = interactive && r.contains(pointer.x, pointer.y);
            draw_button(surface, r, label, active, hovered, enabled, theme);
            if interactive && enabled && pointer.left_pressed && hovered {
                clicked = Some(cmd);
            }
        }
        let _ = y;

        clicked
    }
}
