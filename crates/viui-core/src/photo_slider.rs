//! Photo Studio sliders request one native amount action per frame. Only live
//! meter or label changes acknowledge a step, even if the native returns true.

use crate::fwui_hooks::{PhotoRowSnapshot, PhotoTelemetrySnapshot};
use crate::host::title::NativeBackend;
use crate::H_SET_CONTROL_VALUE_NEXT_FRAME;
use std::time::{Duration, Instant};

// ABI verified 0x146191964 / 0x146191960: decrease / increase action hashes (u32).
const INPUT_GAME_MENU_DECREASE_AMOUNT: u32 = 0xB671_62ED;
const INPUT_GAME_MENU_INCREASE_AMOUNT: u32 = 0x5909_B64B;

pub(super) fn submit_amount(
    natives: &dyn NativeBackend,
    dir: i8,
    enabled: impl FnOnce(u32) -> bool,
) -> bool {
    let action = match dir {
        -1 => INPUT_GAME_MENU_DECREASE_AMOUNT,
        1 => INPUT_GAME_MENU_INCREASE_AMOUNT,
        _ => return false,
    };
    if !natives.on_script_thread() || !natives.exists(H_SET_CONTROL_VALUE_NEXT_FRAME) || !enabled(action) {
        return false;
    }
    let args = [2_u64, u64::from(action), u64::from(1.0_f32.to_bits())];
    let mut result = [0_u64];
    // ABI verified 0x144bd5e70: group i32 (cell 0), action hash u32 (cell 1), f32 bits (cell 2) -> BOOL; writes pending amount at 0x140a04db0.
    let ok = unsafe { natives.invoke(H_SET_CONTROL_VALUE_NEXT_FRAME, &args, &mut result) };
    ok && (result[0] as u32) != 0
}

const EPSILON: f32 = 1e-4;
const STALL_TIMEOUT: Duration = Duration::from_millis(800);
const MAX_DURATION: Duration = Duration::from_millis(6000);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PhotoSliderGoal {
    Steps { dir: i8, remaining: u32 },
    TargetFrac { target_frac: f32, dir: i8 },
}

fn target_offset(row: &PhotoRowSnapshot, frac: f32) -> (f32, f32) {
    let span = (row.meter_max - row.meter_min).abs();
    let target = row.meter_min + span * frac.clamp(0.0, 1.0);
    (target - row.meter_value, span)
}

impl PhotoSliderGoal {
    pub fn steps(delta: i32) -> Self {
        Self::Steps {
            dir: delta.signum() as i8,
            remaining: delta.unsigned_abs(),
        }
    }

    pub fn target(row: &PhotoRowSnapshot, target_frac: f32) -> Self {
        let (offset, _) = target_offset(row, target_frac);
        Self::TargetFrac {
            target_frac,
            dir: if offset > 0.0 { 1 } else { -1 },
        }
    }

    fn direction(self) -> i8 {
        match self {
            Self::Steps { dir, .. } | Self::TargetFrac { dir, .. } => dir,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum PhotoSliderTick {
    WaitForFocus,
    Step(i8),
    Stop(&'static str),
}

pub(super) struct PhotoSliderDrive {
    tab: u32,
    pub row: u32,
    goal: PhotoSliderGoal,
    started_at: Instant,
    last_progress_at: Instant,
    last_value: f32,
    last_text: String,
    initial_focus: bool,
}

impl PhotoSliderDrive {
    pub fn matches(&self, tab: u32, row: u32) -> bool {
        (self.tab, self.row) == (tab, row)
    }

    pub fn new(tab: u32, row: &PhotoRowSnapshot, goal: PhotoSliderGoal, now: Instant) -> Self {
        Self {
            tab,
            row: row.index,
            goal,
            started_at: now,
            last_progress_at: now,
            last_value: row.meter_value,
            last_text: row.value.clone(),
            initial_focus: true,
        }
    }

    pub fn update(&mut self, row: &PhotoRowSnapshot, goal: PhotoSliderGoal, now: Instant) {
        use PhotoSliderGoal::*;
        match (&mut self.goal, goal) {
            (
                Steps { dir, remaining },
                Steps {
                    dir: next,
                    remaining: extra,
                },
            ) if *dir == next => {
                *remaining = remaining.saturating_add(extra).min(50);
                // Repeated input is not evidence of meter progress.
            }
            (
                TargetFrac { target_frac, .. },
                TargetFrac {
                    target_frac: next, ..
                },
            ) => {
                // A stationary pointer can submit the same target every frame.
                // Keep its direction through a crossing and preserve both deadlines.
                if *target_frac != next {
                    if self.goal.direction() != goal.direction() {
                        self.last_value = row.meter_value;
                        self.last_text.clone_from(&row.value);
                    }
                    self.goal = goal;
                }
            }
            _ => {
                // A reversed step or a different gesture replaces the old goal.
                // It does not get a fresh grace tick for lost focus.
                let initial_focus = self.initial_focus;
                *self = Self::new(self.tab, row, goal, now);
                self.initial_focus = initial_focus;
            }
        }
    }

    pub fn tick(&mut self, photo: &PhotoTelemetrySnapshot, now: Instant) -> PhotoSliderTick {
        use PhotoSliderTick::*;
        if !photo.active || photo.ui_hidden || photo.active_tab != self.tab {
            return Stop("page changed");
        }
        let Some(row) = photo
            .rows
            .iter()
            .find(|r| r.index == self.row && !r.disabled && r.has_meter)
        else {
            return Stop("row unavailable");
        };
        if now.duration_since(self.started_at) >= MAX_DURATION {
            return Stop("timeout");
        }
        let initial_focus = std::mem::take(&mut self.initial_focus);
        if photo.selected_row != self.row as i32 {
            // Only step the row whose focus was confirmed.
            return if initial_focus {
                WaitForFocus
            } else {
                Stop("focus lost")
            };
        }

        let dir = self.goal.direction();
        let cur = row.meter_value;
        if (dir < 0 && cur <= row.meter_min + EPSILON)
            || (dir > 0 && cur >= row.meter_max - EPSILON)
        {
            return Stop("endpoint");
        }
        let motion = (cur - self.last_value) * f32::from(dir);
        if motion > EPSILON || (motion >= 0.0 && row.value != self.last_text) {
            self.last_value = cur;
            self.last_text.clone_from(&row.value);
            self.last_progress_at = now;
            if let PhotoSliderGoal::Steps { remaining, .. } = &mut self.goal {
                *remaining = remaining.saturating_sub(1);
            }
        }
        match self.goal {
            PhotoSliderGoal::Steps { remaining: 0, .. } => return Stop("done"),
            PhotoSliderGoal::TargetFrac { target_frac, .. } => {
                let (offset, span) = target_offset(row, target_frac);
                if span <= 1e-6 || offset * f32::from(dir) <= (span * 0.015).max(0.51) {
                    return Stop("target");
                }
            }
            _ => {}
        }
        if now.duration_since(self.last_progress_at) >= STALL_TIMEOUT {
            return Stop("stalled");
        }
        Step(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PhotoSliderTick::*;

    fn photo() -> PhotoTelemetrySnapshot {
        PhotoTelemetrySnapshot {
            active: true,
            active_tab: 1,
            selected_row: 2,
            rows: vec![PhotoRowSnapshot {
                index: 2,
                has_meter: true,
                meter_max: 100.0,
                meter_value: 50.0,
                value: "50%".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn steps(photo: &PhotoTelemetrySnapshot, delta: i32, now: Instant) -> PhotoSliderDrive {
        PhotoSliderDrive::new(
            photo.active_tab,
            &photo.rows[0],
            PhotoSliderGoal::steps(delta),
            now,
        )
    }

    fn drag(photo: &PhotoTelemetrySnapshot, frac: f32, now: Instant) -> PhotoSliderDrive {
        let row = &photo.rows[0];
        PhotoSliderDrive::new(
            photo.active_tab,
            row,
            PhotoSliderGoal::target(row, frac),
            now,
        )
    }

    #[derive(Default)]
    struct AmountBackend {
        off_thread: bool,
        missing: bool,
        failed: bool,
        rejected: bool,
        calls: std::cell::RefCell<Vec<Vec<u64>>>,
    }

    impl NativeBackend for AmountBackend {
        fn exists(&self, hash: u64) -> bool {
            assert_eq!(hash, H_SET_CONTROL_VALUE_NEXT_FRAME);
            !self.missing
        }

        fn on_script_thread(&self) -> bool {
            !self.off_thread
        }

        unsafe fn invoke(&self, hash: u64, args: &[u64], results: &mut [u64]) -> bool {
            assert_eq!(hash, H_SET_CONTROL_VALUE_NEXT_FRAME);
            assert_eq!(results, &[0]);
            self.calls.borrow_mut().push(args.to_vec());
            results[0] = if self.rejected { 1 << 32 } else { 1 };
            !self.failed
        }
    }

    #[test]
    fn unavailable_amount_actions_never_submit() {
        let mut backend = AmountBackend::default();
        for dir in [-2, 0, 2] {
            assert!(!submit_amount(&backend, dir, |_| true));
        }
        assert!(!submit_amount(&backend, 1, |_| false));
        backend.off_thread = true;
        assert!(!submit_amount(&backend, 1, |_| true));
        backend.off_thread = false;
        backend.missing = true;
        assert!(!submit_amount(&backend, -1, |_| true));
        assert!(backend.calls.borrow().is_empty());
    }

    #[test]
    fn amount_requires_both_invocation_and_native_success() {
        let mut backend = AmountBackend::default();
        backend.failed = true;
        assert!(!submit_amount(&backend, 1, |_| true));
        backend.failed = false;
        backend.rejected = true;
        assert!(!submit_amount(&backend, -1, |_| true));
        assert_eq!(backend.calls.borrow().len(), 2);
    }

    #[test]
    fn speed_and_roll_submit_until_delayed_meter_readback() {
        let now = Instant::now();
        for (index, label, min, start, end, dir, action) in [
            (0, "Speed", 10., 100., 99., -1, 0xB671_62ED_u32),
            (1, "Roll", 0., 50., 51., 1, 0x5909_B64B_u32),
        ] {
            let backend = AmountBackend::default();
            let mut p = photo();
            p.selected_row = index;
            let row = &mut p.rows[0];
            row.index = index as u32;
            row.label = label.into();
            row.meter_start = 0.;
            row.meter_min = min;
            row.meter_value = start;
            row.value = start.to_string();
            let mut drive = steps(&p, dir, now);
            for ms in [0, 16, 32] {
                let Step(direction) = drive.tick(&p, now + Duration::from_millis(ms)) else {
                    panic!("{label} stopped before readback");
                };
                assert!(submit_amount(&backend, direction, |hash| hash == action));
            }
            p.rows[0].meter_value = end;
            assert_eq!(drive.tick(&p, now + Duration::from_millis(48)), Stop("done"));
            assert_eq!(
                *backend.calls.borrow(),
                vec![vec![2, u64::from(action), 0x3f80_0000]; 3]
            );
        }
    }

    #[test]
    fn successful_amount_submissions_and_hold_repeats_cannot_hide_a_stall() {
        let backend = AmountBackend::default();
        let now = Instant::now();
        let p = photo();
        let mut drive = steps(&p, 1, now);
        for ms in [0, 100, 400, 799] {
            let at = now + Duration::from_millis(ms);
            drive.update(&p.rows[0], PhotoSliderGoal::steps(1), at);
            let Step(dir) = drive.tick(&p, at) else {
                panic!("premature stall at {ms} ms");
            };
            assert!(submit_amount(&backend, dir, |_| true));
        }
        assert_eq!(drive.tick(&p, now + STALL_TIMEOUT), Stop("stalled"));
        assert_eq!(backend.calls.borrow().len(), 4);
    }

    #[test]
    fn single_click_stops_before_another_nudge_in_either_direction() {
        let now = Instant::now();
        for dir in [-1i8, 1] {
            let mut p = photo();
            let mut d = steps(&p, i32::from(dir), now);
            assert_eq!(d.tick(&p, now), Step(dir));
            assert_eq!(d.tick(&p, now), Step(dir));
            p.rows[0].meter_value += f32::from(dir);
            assert_eq!(d.tick(&p, now), Stop("done"));
        }
    }

    #[test]
    fn three_steps_count_changes_once_each() {
        let now = Instant::now();
        let mut p = photo();
        let mut d = steps(&p, -3, now);
        for cur in [50., 49., 49., 48.] {
            p.rows[0].meter_value = cur;
            p.rows[0].value = format!("{cur}%");
            assert_eq!(d.tick(&p, now), Step(-1));
        }
        p.rows[0].meter_value = 47.;
        assert_eq!(d.tick(&p, now), Stop("done"));
    }

    #[test]
    fn text_change_counts_only_without_opposite_motion() {
        let now = Instant::now();
        let mut p = photo();
        let mut d = steps(&p, 1, now);
        p.rows[0].value = "49%".into();
        p.rows[0].meter_value = 49.;
        assert_eq!(d.tick(&p, now), Step(1));
        p.rows[0].meter_value = 50.;
        p.rows[0].value = "51%".into();
        assert_eq!(d.tick(&p, now), Stop("done"));
    }

    #[test]
    fn hold_extends_pending_steps_and_reversal_replaces_them() {
        let now = Instant::now();
        let mut p = photo();
        let mut d = steps(&p, 1, now);
        assert_eq!(d.tick(&p, now), Step(1));
        let repeat = now + Duration::from_millis(55);
        p.rows[0].meter_value = 51.;
        d.update(&p.rows[0], PhotoSliderGoal::steps(2), repeat);
        assert_eq!(d.goal, PhotoSliderGoal::steps(3));
        assert_eq!(d.started_at, now);
        assert_eq!(d.last_progress_at, now);
        assert_eq!(d.tick(&p, repeat), Step(1));
        assert_eq!(d.last_progress_at, repeat);
        assert_eq!(d.goal, PhotoSliderGoal::steps(2));
        d.update(&p.rows[0], PhotoSliderGoal::steps(i32::MAX), repeat);
        assert_eq!(d.goal, PhotoSliderGoal::steps(50));
        d.update(&p.rows[0], PhotoSliderGoal::steps(-1), repeat);
        assert_eq!(d.tick(&p, repeat), Step(-1));
        p.rows[0].meter_value = 50.;
        assert_eq!(d.tick(&p, repeat), Stop("done"));
    }

    #[test]
    fn drag_stops_at_tolerance_or_on_crossing_without_reversing() {
        let now = Instant::now();
        for (frac, dir, near, end) in [
            (0.8, 1, 78., 78.5),
            (0.25, -1, 27., 26.5),
            (0.75, 1, 73., 79.),
        ] {
            let mut p = photo();
            let mut d = drag(&p, frac, now);
            p.rows[0].meter_value = near;
            assert_eq!(d.tick(&p, now), Step(dir));
            p.rows[0].meter_value = end;
            d.update(&p.rows[0], PhotoSliderGoal::target(&p.rows[0], frac), now);
            assert_eq!(d.tick(&p, now), Stop("target"));
        }
    }

    #[test]
    fn drag_uses_meter_origin_and_minimum_tolerance() {
        let now = Instant::now();
        let mut p = photo();
        p.rows[0].meter_min = -5.;
        p.rows[0].meter_max = 5.;
        p.rows[0].meter_value = -0.52;
        let mut d = drag(&p, 0.5, now);
        assert_eq!(d.tick(&p, now), Step(1));
        p.rows[0].meter_value = -0.51;
        assert_eq!(d.tick(&p, now), Stop("target"));
        p.rows[0].meter_min = 0.;
        p.rows[0].meter_max = 1e-7;
        p.rows[0].meter_value = 0.;
        assert!(matches!(drag(&p, 1., now).tick(&p, now), Stop(_)));
    }

    #[test]
    fn endpoints_stop_outward_motion_but_allow_return() {
        let now = Instant::now();
        for (value, delta, frac) in [(0., -1, 0.), (100., 1, 1.)] {
            let mut p = photo();
            let mut d = drag(&p, frac, now);
            p.rows[0].meter_value = value;
            assert_eq!(steps(&p, delta, now).tick(&p, now), Stop("endpoint"));
            assert_eq!(d.tick(&p, now), Stop("endpoint"));
            assert_eq!(steps(&p, -delta, now).tick(&p, now), Step(-delta as i8));
        }
    }

    #[test]
    fn stall_clock_restarts_on_progress_and_expires_at_800_ms() {
        let now = Instant::now();
        let mut p = photo();
        let mut d = steps(&p, -3, now);
        let progress = now + Duration::from_millis(700);
        p.rows[0].value = "49%".into();
        assert_eq!(d.tick(&p, progress), Step(-1));
        assert_eq!(d.tick(&p, progress + Duration::from_millis(799)), Step(-1));
        assert_eq!(
            d.tick(&p, progress + Duration::from_millis(800)),
            Stop("stalled")
        );
    }

    #[test]
    fn progressing_drag_expires_at_six_seconds() {
        let now = Instant::now();
        let mut p = photo();
        let mut d = drag(&p, 1., now);
        for i in 1..=12 {
            p.rows[0].meter_value += 1.;
            assert_eq!(
                d.tick(&p, now + Duration::from_millis(i * 500 - 1)),
                Step(1)
            );
        }
        assert_eq!(
            d.tick(&p, now + Duration::from_millis(6000)),
            Stop("timeout")
        );
    }

    #[test]
    fn cancels_on_invalid_page_or_row() {
        let now = Instant::now();
        let p = photo();
        for change in [
            |p: &mut PhotoTelemetrySnapshot| p.active_tab += 1,
            |p: &mut PhotoTelemetrySnapshot| p.rows.clear(),
            |p: &mut PhotoTelemetrySnapshot| p.rows[0].disabled = true,
            |p: &mut PhotoTelemetrySnapshot| p.rows[0].has_meter = false,
            |p: &mut PhotoTelemetrySnapshot| p.ui_hidden = true,
            |p: &mut PhotoTelemetrySnapshot| p.active = false,
        ] {
            let mut changed = p.clone();
            change(&mut changed);
            assert!(matches!(steps(&p, 1, now).tick(&changed, now), Stop(_)));
        }
    }

    #[test]
    fn focus_grace_is_one_tick_and_never_nudges_another_row() {
        let now = Instant::now();
        let mut p = photo();
        p.selected_row = 0;
        let mut d = steps(&p, 1, now);
        assert_eq!(d.tick(&p, now), WaitForFocus);
        assert_eq!(d.tick(&p, now), Stop("focus lost"));
        let mut d = steps(&p, 1, now);
        assert_eq!(d.tick(&p, now), WaitForFocus);
        p.selected_row = 2;
        assert_eq!(d.tick(&p, now), Step(1));
        p.selected_row = -1;
        d.update(&p.rows[0], PhotoSliderGoal::steps(1), now);
        assert_eq!(d.tick(&p, now), Stop("focus lost"));
    }

    #[test]
    fn drag_updates_keep_cadence_and_deadlines_until_pointer_reverses() {
        let now = Instant::now();
        let mut p = photo();
        let mut d = drag(&p, 0.7, now);
        assert_eq!(d.tick(&p, now), Step(1));
        let later = now + Duration::from_millis(55);
        p.rows[0].meter_value = 71.;
        d.update(&p.rows[0], PhotoSliderGoal::target(&p.rows[0], 0.9), later);
        assert_eq!(d.tick(&p, later), Step(1));
        assert_eq!(d.started_at, now);
        assert_eq!(d.last_progress_at, later);
        d.update(&p.rows[0], PhotoSliderGoal::target(&p.rows[0], 0.6), later);
        assert_eq!(d.tick(&p, later), Step(-1));
        let deadline = later + Duration::from_millis(800);
        d.update(
            &p.rows[0],
            PhotoSliderGoal::target(&p.rows[0], 0.4),
            deadline,
        );
        assert_eq!(d.tick(&p, deadline), Stop("stalled"));
    }
}
