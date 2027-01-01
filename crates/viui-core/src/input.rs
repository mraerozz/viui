//! Input, pointer state, and focus/cursor arbitration across `HudPassive`, `ModalCursor`, and
//! `HoldWheel` panels.

use crate::host::input::{
    BLOCK_KEYBOARD, BLOCK_MOUSE, BLOCK_PAD_NAV, Input, MOUSE_LEFT, MOUSE_RIGHT,
};
use viui_sdk::InputMode;

use crate::render::Rect;

/// Per-frame pointer and button edge snapshot consumed by active VIUI panels.
#[derive(Clone, Copy, Debug, Default)]
pub struct PointerFrame {
    pub x: f32,
    pub y: f32,
    pub dx: f32,
    pub dy: f32,
    pub wheel: i32,
    pub left_down: bool,
    pub left_pressed: bool,
    pub left_released: bool,
    pub right_pressed: bool,
}

/// Manages OS cursor visibility, exclusive focus, and title input blocking cleanly.
#[derive(Default)]
pub struct InputRouter {
    prev_left_down: bool,
    prev_right_down: bool,
    pending_left_pressed: bool,
    pending_left_released: bool,
    pending_right_pressed: bool,
    pending_wheel: i32,
    last_x: f32,
    last_y: f32,
    has_pointer: bool,
    synthetic_pointer: Option<(f32, f32)>,
    cursor_shown: bool,
    focus_held: bool,
    active_mode: InputMode,
    /// Optional overlay rect that consumes mouse clicks without blocking the rest of the screen
    /// (used by the non-occluding top quick-category pill bar on Settings).
    passive_capture_zone: Option<Rect>,
}

impl InputRouter {
    pub(crate) fn active_mode(&self) -> InputMode {
        self.active_mode
    }

    /// Check both the last arbitration and any panel that opened between ticks.
    pub fn keypad_available(&self, focused: bool, exclusive: bool, mode: InputMode) -> bool {
        focused
            && !exclusive
            && !self.focus_held
            && self.active_mode == InputMode::HudPassive
            && mode == InputMode::HudPassive
    }

    pub fn clear_edges(&mut self) {
        self.pending_left_pressed = false;
        self.pending_left_released = false;
        self.pending_right_pressed = false;
        self.pending_wheel = 0;
    }

    /// Updates the optional non-modal capture rect (e.g., Settings top pill bar).
    pub fn set_passive_capture_zone(&mut self, zone: Option<Rect>) {
        self.passive_capture_zone = zone;
    }

    /// Immediately requests cursor visibility and exclusive focus when `ModalCursor` becomes
    /// active (e.g., from `overlay()` on the very first frame Pause opens, before `tick()` runs).
    pub fn ensure_modal_focus(&mut self, input: Input) {
        if !input.window_focused() {
            return;
        }
        if !self.cursor_shown {
            input.set_cursor_visible(true);
            self.cursor_shown = true;
        }
        self.focus_held = input.focus(true);
        self.active_mode = InputMode::ModalCursor;
    }

    /// Records raw mouse listener events from `NativeMod::on_mouse`.
    /// Returns `true` to consume mouse input when an interactive VIUI panel is active.
    pub fn on_mouse(
        &mut self,
        buttons: u8,
        _dx: i32,
        _dy: i32,
        wheel: i32,
        interactive_now: bool,
    ) -> bool {
        let left = (buttons & 1) != 0;
        let right = (buttons & 2) != 0;
        let in_passive = self
            .passive_capture_zone
            .is_some_and(|rect| rect.contains(self.last_x, self.last_y));
        let capture = interactive_now
            || matches!(self.active_mode, InputMode::ModalCursor | InputMode::HoldWheel)
            || in_passive;

        if capture {
            if left && !self.prev_left_down {
                self.pending_left_pressed = true;
            }
            if !left && self.prev_left_down {
                self.pending_left_released = true;
            }
            if right && !self.prev_right_down {
                self.pending_right_pressed = true;
            }
            if wheel != 0 {
                self.pending_wheel = self.pending_wheel.saturating_add(wheel);
            }
        }

        // Always track button state so held gameplay clicks never emit a phantom edge on ESC entry.
        self.prev_left_down = left;
        self.prev_right_down = right;

        capture
    }

    /// Captures only left mouse button clicks over the built-in weapon wheel while letting
    /// mouse motion and scroll wheel pass through to PengVIn's native wheel cursor/cycling.
    pub fn on_wheel_click(&mut self, buttons: u8) -> bool {
        let left = (buttons & 1) != 0;
        let edge = left != self.prev_left_down;
        if left && !self.prev_left_down {
            self.pending_left_pressed = true;
        }
        if !left && self.prev_left_down {
            self.pending_left_released = true;
        }
        self.prev_left_down = left;
        self.prev_right_down = (buttons & 2) != 0;
        left || edge
    }

    /// Updates cursor/focus arbitration on the tick thread based on the highest-priority open panel.
    pub fn sync_arbitration(&mut self, input: Input, mode: InputMode, keep_cursor_visible: bool) {
        let focused_window = input.window_focused();
        let effective = if focused_window {
            mode
        } else {
            InputMode::HudPassive
        };
        let was_interactive =
            matches!(self.active_mode, InputMode::ModalCursor | InputMode::HoldWheel);
        let is_interactive = matches!(effective, InputMode::ModalCursor | InputMode::HoldWheel);
        if was_interactive && !is_interactive {
            self.clear_edges();
        }
        self.active_mode = effective;

        let want_cursor = (focused_window && keep_cursor_visible) || is_interactive;
        let want_focus = matches!(effective, InputMode::ModalCursor);

        if want_cursor {
            if !self.cursor_shown {
                input.set_cursor_visible(true);
                self.cursor_shown = true;
            }
        } else if self.cursor_shown {
            input.set_cursor_visible(false);
            self.cursor_shown = false;
        }

        if want_focus {
            // Re-verify focus on each tick so we never lose it silently in a race with other mods.
            self.focus_held = input.focus(true);
        } else if self.focus_held {
            let _ = input.focus(false);
            self.focus_held = false;
        }

        match effective {
            InputMode::ModalCursor => {
                input.block_title(BLOCK_MOUSE | BLOCK_KEYBOARD | BLOCK_PAD_NAV);
            }
            InputMode::HoldWheel => {
                // Keep W/A/S/D driving & movement alive while blocking mouse aim/fire!
                input.block_title(BLOCK_MOUSE);
            }
            InputMode::HudPassive => {}
        }
    }

    /// Injects a synthetic pointer position (and optional click) for console/automated testing.
    pub fn inject_pointer(&mut self, x: f32, y: f32, click: bool) {
        self.synthetic_pointer = Some((x, y));
        if click {
            self.pending_left_pressed = true;
            self.pending_left_released = true;
        }
    }

    /// Injects a synthetic scroll-wheel delta (`+1` up, `-1` down) for console/automated testing.
    pub fn inject_wheel(&mut self, delta: i32) {
        self.pending_wheel = self.pending_wheel.saturating_add(delta);
    }

    /// Consumes pending pointer edges and produces a frame snapshot for the overlay render/update.
    ///
    /// Also checks live `raw_mouse_buttons` (`input_more.mouse_buttons`) as a deduplicated backup
    /// rising/falling-edge source so a first click right after a focus handoff is never dropped.
    pub fn sample_frame(&mut self, input: Input, raw_mouse_buttons: u32) -> PointerFrame {
        let (x, y) = if let Some((sx, sy)) = self.synthetic_pointer.take() {
            (sx, sy)
        } else if let Some((px, py)) = input.pointer_pos() {
            (px, py)
        } else {
            (self.last_x, self.last_y)
        };
        let (dx, dy) = if self.has_pointer {
            (x - self.last_x, y - self.last_y)
        } else {
            (0.0, 0.0)
        };
        self.last_x = x;
        self.last_y = y;
        self.has_pointer = true;

        let in_passive = self
            .passive_capture_zone
            .is_some_and(|rect| rect.contains(x, y));
        let capture_live = self.active_mode != InputMode::HudPassive || in_passive;
        if capture_live {
            let live_left = (raw_mouse_buttons & MOUSE_LEFT) != 0;
            let live_right = (raw_mouse_buttons & MOUSE_RIGHT) != 0;
            if live_left && !self.prev_left_down {
                self.pending_left_pressed = true;
                self.prev_left_down = true;
            } else if !live_left && self.prev_left_down {
                self.pending_left_released = true;
                self.prev_left_down = false;
            }
            if live_right && !self.prev_right_down {
                self.pending_right_pressed = true;
                self.prev_right_down = true;
            } else if !live_right && self.prev_right_down {
                self.prev_right_down = false;
            }
        }

        let frame = PointerFrame {
            x,
            y,
            dx,
            dy,
            wheel: std::mem::take(&mut self.pending_wheel),
            left_down: self.prev_left_down,
            left_pressed: std::mem::take(&mut self.pending_left_pressed),
            left_released: std::mem::take(&mut self.pending_left_released),
            right_pressed: std::mem::take(&mut self.pending_right_pressed),
        };
        frame
    }

    pub fn release_all(&mut self, input: Input) {
        if self.cursor_shown {
            input.set_cursor_visible(false);
            self.cursor_shown = false;
        }
        if self.focus_held {
            input.focus(false);
            self.focus_held = false;
        }
        self.active_mode = InputMode::HudPassive;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keypad_requires_window_focus_and_no_interactive_or_exclusive_owner() {
        let mut router = InputRouter::default();
        let passive = InputMode::HudPassive;
        assert!(router.keypad_available(true, false, passive));
        assert!(!router.keypad_available(false, false, passive));
        assert!(!router.keypad_available(true, true, passive));
        router.focus_held = true;
        assert!(!router.keypad_available(true, false, passive));
        router.focus_held = false;
        for mode in [InputMode::ModalCursor, InputMode::HoldWheel] {
            router.active_mode = passive;
            assert!(!router.keypad_available(true, false, mode));
            router.active_mode = mode;
            assert!(!router.keypad_available(true, false, passive));
        }
    }

    #[test]
    fn mouse_edges_trigger_once_and_consume_when_interactive() {
        let mut router = InputRouter {
            active_mode: InputMode::HoldWheel,
            ..Default::default()
        };
        assert!(router.on_mouse(1, 0, 0, 120, false));
        assert!(router.pending_left_pressed);
        assert_eq!(router.pending_wheel, 120);
        assert!(router.on_mouse(0, 0, 0, 0, false));
        assert!(router.pending_left_released);
    }

    #[test]
    fn live_interactive_captures_first_click_and_ignores_gameplay_edges() {
        let mut router = InputRouter::default();
        // Gameplay click while inactive must NOT queue a stale pending click edge.
        assert!(!router.on_mouse(1, 0, 0, 120, false));
        assert!(!router.pending_left_pressed);
        assert_eq!(router.pending_wheel, 0);
        // Releasing gameplay button before opening Pause resets state cleanly.
        assert!(!router.on_mouse(0, 0, 0, 0, false));
        // On the very first frame Pause becomes active (even before tick updates active_mode),
        // passing `interactive_now = true` captures and queues the click immediately!
        assert!(router.on_mouse(1, 0, 0, 0, true));
        assert!(router.pending_left_pressed);
    }
}
