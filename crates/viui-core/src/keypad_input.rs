//! Physical and diagnostic keypad edges feed one bounded queue. Only the script
//! tick resolves title objects, changes the selection and raises an action.
use crate::H_SET_CONTROL_VALUE_NEXT_FRAME;
use crate::keypad_trace::{self, KeypadSnapshot, MINIGAME_ACTION};
use crate::host::{
    Host,
    draw::Overlay,
    input::{VK_0, VK_9, VK_BACK, VK_C, VK_NUMPAD0, VK_NUMPAD9},
};
use crate::render::Rect;
use serde_json::json;
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicBool, Ordering},
};

const CAPACITY: usize = 32;
const TIMEOUT: u8 = 15;
const BUTTON_BACKSPACE: u32 = 9;
const BUTTON_CLEAR: u32 = 11;

pub(crate) fn diagnostic_vk(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [d @ b'0'..=b'9'] => Some(*d),
        b"backspace" | b"back" => Some(VK_BACK),
        b"c" | b"clear" => Some(VK_C),
        _ => match name.strip_prefix("numpad")?.as_bytes() {
            [d @ b'0'..=b'9'] => Some(VK_NUMPAD0 + (d - b'0')),
            _ => None,
        },
    }
}

pub(crate) fn mapped(vk: u8) -> bool {
    button(vk).is_some()
}

fn button(vk: u8) -> Option<u32> {
    let digit = match vk {
        VK_BACK => return Some(BUTTON_BACKSPACE),
        VK_C => return Some(BUTTON_CLEAR),
        VK_0..=VK_9 => vk - VK_0,
        VK_NUMPAD0..=VK_NUMPAD9 => vk - VK_NUMPAD0,
        _ => return None,
    };
    Some(if digit == 0 { 10 } else { u32::from(digit - 1) })
}

#[derive(Default, Debug, PartialEq, Eq)]
enum State {
    #[default]
    Idle,
    WaitingCommit {
        receiver: u64,
        selected: u32,
        baseline_mut_cnt: u32,
        ticks_waited: u8,
    },
    ReleaseTick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputError {
    Enqueue(&'static str),
    Commit(&'static str),
}

impl InputError {
    fn message(self) -> &'static str {
        match self {
            Self::Enqueue(message) | Self::Commit(message) => message,
        }
    }
}

pub(crate) struct KeypadInput {
    enabled: bool,
    active: AtomicBool,
    snapshot: Option<KeypadSnapshot>,
    state: State,
    queue: VecDeque<u32>,
    // Diagnostic holds and physical holds must not release one another.
    held: [u128; 2],
    enqueued_count: u64,
    injected_count: u64,
    completed_count: u64,
    timeout_count: u64,
    last_error: Option<InputError>,
}

impl Default for KeypadInput {
    fn default() -> Self {
        Self {
            enabled: true,
            active: AtomicBool::new(false),
            snapshot: None,
            state: State::Idle,
            queue: VecDeque::new(),
            held: [0; 2],
            enqueued_count: 0,
            injected_count: 0,
            completed_count: 0,
            timeout_count: 0,
            last_error: None,
        }
    }
}

impl KeypadInput {
    pub(crate) fn is_active(&self) -> bool {
        self.enabled && self.active.load(Ordering::Acquire)
    }

    fn accepting(&self, free: bool) -> bool {
        self.enabled && free && self.active.load(Ordering::Acquire)
    }

    fn enqueue(&mut self, value: u32) -> bool {
        if self.queue.len() == CAPACITY {
            self.last_error = Some(InputError::Enqueue("queue full"));
            return false;
        }
        self.queue.push_back(value);
        self.enqueued_count += 1;
        true
    }

    // PengVIn retains a consumed press in Key::Mod until key-up, filtering
    // held keys before Rico translates numpad directions to right-stick bits.
    pub(crate) fn key(
        &mut self,
        vk: u8,
        down: bool,
        repeats: u16,
        free: bool,
        diagnostic: bool,
    ) -> bool {
        self.key_with_result(vk, down, repeats, free, diagnostic).0
    }

    /// Returns `(consumed, enqueued)` so diagnostic callers can distinguish a
    /// suppressed press from a dropped press when the queue is full.
    pub(crate) fn key_with_result(
        &mut self,
        vk: u8,
        down: bool,
        repeats: u16,
        free: bool,
        diagnostic: bool,
    ) -> (bool, bool) {
        let Some(value) = button(vk) else {
            return (false, false);
        };
        let bit = 1u128 << vk;
        let source = usize::from(diagnostic);
        let held = self.held[source] & bit != 0;
        if !down {
            self.held[source] &= !bit;
            return (held, false);
        }
        if held {
            return (true, false);
        }
        if !self.accepting(free) || repeats != 0 {
            return (false, false);
        }
        self.held[source] |= bit;
        let enqueued = self.enqueue(value);
        (true, enqueued)
    }

    fn reset(&mut self) {
        self.active.store(false, Ordering::Release);
        self.snapshot = None;
        self.last_error = None;
        self.state = State::Idle;
        self.queue.clear();
        // Keep ownership of any already consumed key until its matching release.
    }

    pub(crate) fn tick(&mut self, host: &Host, free: bool) {
        let current = if self.enabled && free {
            keypad_trace::live_keypad(host)
                .filter(|_| host.natives().exists(H_SET_CONTROL_VALUE_NEXT_FRAME))
        } else {
            None
        };
        self.advance(current, |snapshot, selected| {
            inject(host, snapshot, selected)
        });
    }

    fn advance(
        &mut self,
        current: Option<KeypadSnapshot>,
        inject: impl FnOnce(KeypadSnapshot, u32) -> Result<(), &'static str>,
    ) {
        let Some(mut snapshot) = current else {
            self.reset();
            return;
        };
        let expected_receiver = match self.state {
            State::WaitingCommit { receiver, .. } => Some(receiver),
            _ => self.snapshot.map(|s| s.receiver),
        };
        if expected_receiver.is_some_and(|receiver| receiver != snapshot.receiver)
            || self.snapshot.is_some_and(|s| s.owner != snapshot.owner)
        {
            self.reset();
        }
        self.active.store(true, Ordering::Release);
        match &mut self.state {
            State::Idle => {
                if let Some(selected) = self.queue.pop_front() {
                    match inject(snapshot, selected) {
                        Ok(()) => {
                            self.injected_count += 1;
                            snapshot.selected = selected;
                            snapshot.col = selected % 3;
                            snapshot.row = selected / 3;
                            self.state = State::WaitingCommit {
                                receiver: snapshot.receiver,
                                selected,
                                baseline_mut_cnt: snapshot.mut_cnt,
                                ticks_waited: 0,
                            };
                        }
                        Err(error) => {
                            self.reset();
                            self.last_error = Some(InputError::Commit(error));
                            return;
                        }
                    }
                }
            }
            State::WaitingCommit {
                selected,
                baseline_mut_cnt,
                ticks_waited,
                ..
            } => {
                *ticks_waited += 1;
                if snapshot.mut_cnt != *baseline_mut_cnt {
                    self.completed_count += 1;
                    if matches!(self.last_error, Some(InputError::Commit(_))) {
                        self.last_error = None;
                    }
                    self.state = State::ReleaseTick;
                } else if *ticks_waited >= TIMEOUT {
                    self.timeout_count += 1;
                    if matches!(*selected, BUTTON_BACKSPACE | BUTTON_CLEAR) {
                        self.last_error = Some(InputError::Commit("commit timeout (edit key no-op)"));
                    } else {
                        self.last_error = Some(InputError::Commit("commit timeout (queue cancelled)"));
                        self.queue.clear();
                    }
                    self.state = State::ReleaseTick;
                }
            }
            State::ReleaseTick => self.state = State::Idle,
        }
        self.snapshot = Some(snapshot);
    }

    fn send(&mut self, mut seq: &str, free: bool) -> Result<(), String> {
        if !self.accepting(free) {
            return Err("keypad inactive or keyboard focus unavailable".into());
        }
        if seq.is_empty() {
            return Err("expected digits, bs or c".into());
        }
        let mut values = Vec::new();
        while !seq.is_empty() {
            let vk = if let Some(rest) = seq.strip_prefix("bs") {
                seq = rest;
                VK_BACK
            } else if let Some(rest) = seq.strip_prefix("clr").or_else(|| seq.strip_prefix('c')) {
                seq = rest;
                VK_C
            } else if seq.as_bytes()[0].is_ascii_digit() {
                let digit = seq.as_bytes()[0];
                seq = &seq[1..];
                digit
            } else {
                return Err("expected digits, bs or c".into());
            };
            if self.queue.len() + values.len() == CAPACITY {
                self.last_error = Some(InputError::Enqueue("queue full"));
                return Err("queue full".into());
            }
            values.push(button(vk).unwrap());
        }
        for value in values {
            self.enqueue(value);
        }
        Ok(())
    }

    pub(crate) fn command(&mut self, args: &[&str], free: bool) -> Result<String, String> {
        match args {
            [] | ["status"] => {}
            ["enable"] => self.enabled = true,
            ["disable"] => {
                self.enabled = false;
                self.reset();
            }
            ["send", seq] => self.send(seq, free)?,
            _ => return Err("expected status, enable, disable or send <digits/bs/c>".into()),
        }
        let state = match self.state {
            State::Idle => "Idle",
            State::WaitingCommit { .. } => "WaitingCommit",
            State::ReleaseTick => "ReleaseTick",
        };
        let s = self.snapshot;
        Ok(json!({
            "enabled": self.enabled, "active": self.accepting(free),
            "state": state, "queue_len": self.queue.len(),
            "col": s.map(|s| s.col), "row": s.map(|s| s.row),
            "selected": s.map(|s| s.selected), "mut_cnt": s.map(|s| s.mut_cnt),
            "last_button_d8": s.map(|s| s.last_button_d8), "limit_len": s.map(|s| s.limit_len),
            "enqueued_count": self.enqueued_count, "injected_count": self.injected_count,
            "completed_count": self.completed_count, "timeout_count": self.timeout_count,
            "last_error": self.last_error.map(InputError::message),
        })
        .to_string())
    }
}

fn selection_fields(snapshot: KeypadSnapshot, selected: u32) -> [(usize, u32, u32); 3] {
    [
        (0x78, selected, snapshot.selected),
        (0x10, selected % 3, snapshot.col),
        (0x14, selected / 3, snapshot.row),
    ]
}

fn rollback(
    k: usize,
    fields: &[(usize, u32, u32)],
    mut write: impl FnMut(usize, u32) -> bool,
) -> bool {
    let mut ok = true;
    for &(offset, _, old) in fields.iter().rev() {
        if !write(k + offset, old) {
            ok = false;
        }
    }
    ok
}

// ABI verified 0x0d6a78: three i32 stores, in stock order. Never edit Q or the PIN.
fn select(
    snapshot: KeypadSnapshot,
    selected: u32,
    mut write: impl FnMut(usize, u32) -> bool,
) -> Result<(), &'static str> {
    let k = snapshot.owner.k;
    let fields = selection_fields(snapshot, selected);
    for (i, &(offset, value, _)) in fields.iter().enumerate() {
        if !write(k + offset, value) {
            if !rollback(k, &fields[..i], write) {
                return Err("selection rollback failed");
            }
            return Err("selection write failed");
        }
    }
    Ok(())
}

fn inject_with(
    snapshot: KeypadSnapshot,
    selected: u32,
    mut write: impl FnMut(usize, u32) -> bool,
    invoke: impl FnOnce() -> bool,
) -> Result<(), &'static str> {
    select(snapshot, selected, &mut write)?;
    if invoke() {
        Ok(())
    } else {
        let fields = selection_fields(snapshot, selected);
        if rollback(snapshot.owner.k, &fields, write) {
            Err("action injection failed")
        } else {
            Err("action injection rollback failed")
        }
    }
}

fn inject(host: &Host, snapshot: KeypadSnapshot, selected: u32) -> Result<(), &'static str> {
    let mem = host.memory();
    let natives = host.natives();
    let args = [0, u64::from(MINIGAME_ACTION), u64::from(1.0f32.to_bits())];
    let mut result = [0];
    // SAFETY: this tick validated the direct receiver and selection fields.
    inject_with(
        snapshot,
        selected,
        |addr, value| unsafe { mem.write(addr, &value.to_le_bytes()) },
        || {
            // ABI verified 0x04BD5E70: ECX group, EDX action hash, XMM2 f32 from cell 2 -> BOOL.
            // SAFETY: script tick only, three scalar cells and one return cell.
            let ok = unsafe { natives.invoke(H_SET_CONTROL_VALUE_NEXT_FRAME, &args, &mut result) };
            ok && result[0] as u32 != 0
        },
    )
}

/// Renders an unobtrusive, borderless native-style keypad hint beside the centered 3D keypad.
pub(crate) fn render_hint(surface: &Overlay) {
    let s = (surface.height / 720.0).clamp(0.75, 2.5);
    let x = (surface.width * 0.5 + surface.height * 0.175)
        .clamp(16.0 * s, (surface.width - 190.0 * s).max(16.0 * s));

    let fg = [0.96_f32, 0.96, 0.96, 0.96];
    let shadow = [0.0_f32, 0.0, 0.0, 0.85];
    let cap_bg = [0.04_f32, 0.04, 0.04, 0.72];
    let cap_outline = [1.0_f32, 1.0, 1.0, 0.90];
    let row_h = 26.0 * s;
    let gap = 9.0 * s;
    let key_w = 50.0 * s;
    let label_x = x + key_w + 12.0 * s;
    let key_scale = 0.78 * s;
    let lbl_scale = 0.88 * s;
    let k = 15.0 * s;
    let kg = 2.0 * s;
    let total_h = (row_h + gap) * 3.0 + 2.0 * s + k * 2.0 + kg;
    let mut y = (surface.height * 0.48 - total_h * 0.5)
        .clamp(16.0 * s, (surface.height - total_h - 16.0 * s).max(16.0 * s));

    let draw_cap = |r: Rect| {
        surface.rect(r.x, r.y, r.w, r.h, cap_bg, 2.0 * s);
        surface.outline(r.x, r.y, r.w, r.h, cap_outline, 2.0 * s, 1.2 * s);
    };
    let draw_cap_text = |r: Rect, label: &str, scale: f32| {
        draw_cap(r);
        let (_, lh) = surface.measure(label, scale);
        surface.text(
            r.x + r.w * 0.5,
            r.y + (r.h - lh.max(10.0 * s)) * 0.5,
            label,
            scale,
            fg,
            1,
        );
    };
    let draw_label = |row_y: f32, row_height: f32, label: &str| {
        let (_, lh) = surface.measure(label, lbl_scale);
        let ty = row_y + (row_height - lh.max(11.0 * s)) * 0.5;
        surface.text(label_x + 1.2 * s, ty + 1.2 * s, label, lbl_scale, shadow, 0);
        surface.text(label_x, ty, label, lbl_scale, fg, 0);
    };

    // Row 1: C — Clear
    draw_cap_text(Rect::new(x, y, row_h, row_h), "C", key_scale);
    draw_label(y, row_h, "Clear");
    y += row_h + gap;

    // Row 2: Backspace arrow — Delete
    let bs_rect = Rect::new(x, y, 42.0 * s, row_h);
    draw_cap(bs_rect);
    let cy = bs_rect.y + bs_rect.h * 0.5;
    let left_x = bs_rect.x + 11.0 * s;
    let right_x = bs_rect.x + bs_rect.w - 11.0 * s;
    let head = 5.0 * s;
    let thick = 1.6 * s;
    surface.line(left_x, cy, right_x, cy, fg, thick);
    surface.line(left_x, cy, left_x + head, cy - head, fg, thick);
    surface.line(left_x, cy, left_x + head, cy + head, fg, thick);
    draw_label(y, row_h, "Delete");
    y += row_h + gap;

    // Row 3: 0-9 — Input
    draw_cap_text(Rect::new(x, y, 44.0 * s, row_h), "0-9", key_scale * 0.92);
    draw_label(y, row_h, "Input");
    y += row_h + gap + 2.0 * s;

    // Row 4: Mini WASD cluster — 4-way arrow cross
    let ks = 0.56 * s;
    draw_cap_text(Rect::new(x + k + kg, y, k, k), "W", ks);
    draw_cap_text(Rect::new(x, y + k + kg, k, k), "A", ks);
    draw_cap_text(Rect::new(x + k + kg, y + k + kg, k, k), "S", ks);
    draw_cap_text(Rect::new(x + (k + kg) * 2.0, y + k + kg, k, k), "D", ks);

    // Vector 4-way navigation arrows (matching native prompt contrast with subtle drop shadow)
    let ax = label_x + 14.0 * s;
    let ay = y + k + kg * 0.5;
    let arm = 10.5 * s;
    let ah = 3.5 * s;
    let draw_cross = |dx_off: f32, dy_off: f32, col: [f32; 4]| {
        let cx = ax + dx_off;
        let cy = ay + dy_off;
        surface.line(cx, cy - arm, cx, cy + arm, col, 1.4 * s);
        surface.line(cx - arm, cy, cx + arm, cy, col, 1.4 * s);
        // Up
        surface.line(cx, cy - arm, cx - ah, cy - arm + ah, col, 1.3 * s);
        surface.line(cx, cy - arm, cx + ah, cy - arm + ah, col, 1.3 * s);
        // Down
        surface.line(cx, cy + arm, cx - ah, cy + arm - ah, col, 1.3 * s);
        surface.line(cx, cy + arm, cx + ah, cy + arm - ah, col, 1.3 * s);
        // Left
        surface.line(cx - arm, cy, cx - arm + ah, cy - ah, col, 1.3 * s);
        surface.line(cx - arm, cy, cx - arm + ah, cy + ah, col, 1.3 * s);
        // Right
        surface.line(cx + arm, cy, cx + arm - ah, cy - ah, col, 1.3 * s);
        surface.line(cx + arm, cy, cx + arm - ah, cy + ah, col, 1.3 * s);
    };
    draw_cross(1.2 * s, 1.2 * s, shadow);
    draw_cross(0.0, 0.0, fg);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::input::{VK_ESCAPE, VK_RETURN};

    fn sample(mut_cnt: u32) -> KeypadSnapshot {
        KeypadSnapshot {
            receiver: 0x10000,
            mut_cnt,
            limit_len: 4,
            ..Default::default()
        }
    }

    fn observe(input: &mut KeypadInput, current: Option<KeypadSnapshot>) {
        input.advance(current, |_, _| panic!("unexpected injection"));
    }

    fn active() -> KeypadInput {
        let mut input = KeypadInput::default();
        observe(&mut input, Some(sample(0)));
        input
    }

    fn press(input: &mut KeypadInput, baseline: u32, expected: u32) {
        input.advance(Some(sample(baseline)), |s, value| {
            assert_eq!(s.mut_cnt, baseline);
            assert_eq!(value, expected);
            Ok(())
        });
        assert_eq!(
            input.state,
            State::WaitingCommit {
                receiver: sample(baseline).receiver,
                selected: expected,
                baseline_mut_cnt: baseline,
                ticks_waited: 0
            }
        );
    }

    #[test]
    fn both_digit_rows_and_backspace_write_the_stock_grid_in_order() {
        for (digit, expected) in [10, 0, 1, 2, 3, 4, 5, 6, 7, 8].into_iter().enumerate() {
            for (name, base) in [
                (digit.to_string(), VK_0),
                (format!("numpad{digit}"), VK_NUMPAD0),
            ] {
                let vk = base + digit as u8;
                assert_eq!(diagnostic_vk(&name), Some(vk));
                assert_eq!(
                    crate::diagnostic_hold(&format!("{name}_down")),
                    Some((vk, true))
                );
                assert_eq!(
                    crate::diagnostic_hold(&format!("{name}_up")),
                    Some((vk, false))
                );
                assert_eq!(button(vk), Some(expected));
            }
        }
        assert_eq!(diagnostic_vk("backspace"), Some(VK_BACK));
        assert_eq!(button(VK_BACK), Some(9));
        assert_eq!(diagnostic_vk("c"), Some(VK_C));
        assert_eq!(diagnostic_vk("clear"), Some(VK_C));
        assert_eq!(button(VK_C), Some(11));
        for value in 0..=11 {
            let mut writes = Vec::new();
            let mut s = sample(0);
            s.owner.k = 0x20000;
            select(s, value, |addr, v| {
                writes.push((addr, v));
                true
            })
            .unwrap();
            assert_eq!(
                writes,
                [(0x20078, value), (0x20010, value % 3), (0x20014, value / 3)]
            );
        }
        for name in ["", "10", "numpad", "numpad10", "numpadX", "enter", "esc"] {
            assert_eq!(diagnostic_vk(name), None);
        }
    }

    #[test]
    fn captures_only_owned_edges_including_clear_button_eleven() {
        let mut input = active();
        for vk in 0..=u8::MAX {
            let mapped = matches!(vk, 0x08 | 0x43 | 0x30..=0x39 | 0x60..=0x69);
            assert_eq!(input.key(vk, true, 0, true, false), mapped);
            assert_eq!(input.key(vk, true, 1, true, false), mapped);
            assert_eq!(input.key(vk, false, 0, true, false), mapped);
        }
        assert_eq!(input.enqueued_count, 22);
        assert!(input.queue.iter().all(|&b| b <= 11));
        assert_eq!(input.queue.iter().filter(|&&b| b == 11).count(), 1);
        for vk in [VK_ESCAPE, VK_RETURN] {
            assert!(!input.key(vk, true, 0, true, true));
        }
    }

    #[test]
    fn clear_key_inactive_is_not_consumed_and_empty_timeout_preserves_queue() {
        let mut inactive = KeypadInput::default();
        assert!(!inactive.key(VK_C, true, 0, true, false));
        let mut input = active();
        input.command(&["send", "c1234"], true).unwrap();
        press(&mut input, 0, BUTTON_CLEAR);
        for _ in 0..TIMEOUT {
            observe(&mut input, Some(sample(0)));
        }
        assert_eq!(input.timeout_count, 1);
        assert_eq!(input.last_error, Some(InputError::Commit("commit timeout (edit key no-op)")));
        assert_eq!(input.queue.len(), 4);
        assert_eq!(input.state, State::ReleaseTick);
        observe(&mut input, Some(sample(0)));
        press(&mut input, 0, 0);
    }

    #[test]
    fn focus_disable_and_releases_follow_the_original_press() {
        let mut input = KeypadInput::default();
        assert!(!input.key(VK_0, true, 0, true, false));
        observe(&mut input, Some(sample(0)));
        assert!(!input.key(VK_0, true, 0, false, false));
        assert!(!input.key(VK_0, true, 1, true, false));
        assert!(!input.key(VK_0, false, 0, true, false));
        assert!(input.command(&["send", "5"], false).is_err());
        assert!(input.key(VK_0, true, 0, true, false));
        assert!(input.key(VK_0, true, 0, true, true));
        assert!(input.key(VK_0, false, 0, true, true));
        assert!(input.key(VK_0, true, 0, true, false));
        assert_eq!(input.enqueued_count, 2);
        input.command(&["disable"], true).unwrap();
        assert!(input.queue.is_empty());
        assert!(input.key(VK_0, false, 0, false, false));
        assert!(!input.key(VK_0, true, 0, true, false));
        input.command(&["enable"], true).unwrap();
        assert!(!input.accepting(true)); // require a new script tick
        observe(&mut input, Some(sample(0)));
        assert!(input.accepting(true));
    }

    #[test]
    fn repeated_digits_require_a_mutation_and_a_whole_release_tick() {
        let mut input = active();
        input.send("55", true).unwrap();
        press(&mut input, u32::MAX, 4);
        observe(&mut input, Some(sample(u32::MAX)));
        assert_eq!(input.completed_count, 0);
        observe(&mut input, Some(sample(1)));
        assert_eq!(input.completed_count, 1);
        assert_eq!(input.state, State::ReleaseTick);
        observe(&mut input, Some(sample(1)));
        assert_eq!(input.state, State::Idle);
        press(&mut input, 1, 4);
        observe(&mut input, Some(sample(3)));
        assert_eq!(input.completed_count, 2);
        assert_eq!(input.injected_count, 2);
    }

    #[test]
    fn commit_completion_preserves_newer_enqueue_error_until_reset() {
        let mut input = active();
        input.send("5", true).unwrap();
        press(&mut input, 0, 4);
        input.send(&"1".repeat(CAPACITY), true).unwrap();
        assert!(input.send("2", true).is_err());
        observe(&mut input, Some(sample(1)));
        assert_eq!(input.completed_count, 1);
        assert_eq!(input.last_error, Some(InputError::Enqueue("queue full")));
        input.reset();
        assert_eq!(input.last_error, None);
    }

    #[test]
    fn empty_backspace_timeout_releases_and_allows_next_digit() {
        let mut input = active();
        input.command(&["send", "bs0"], true).unwrap();
        press(&mut input, 0, 9);
        for _ in 1..TIMEOUT {
            observe(&mut input, Some(sample(0)));
            assert_eq!(input.timeout_count, 0);
        }
        observe(&mut input, Some(sample(0)));
        assert_eq!(input.timeout_count, 1);
        assert_eq!(input.completed_count, 0);
        assert_eq!(input.state, State::ReleaseTick);
        observe(&mut input, Some(sample(0)));
        press(&mut input, 0, 10);
        assert_eq!(input.last_error, Some(InputError::Commit("commit timeout (edit key no-op)")));
        observe(&mut input, Some(sample(1)));
        assert_eq!(input.completed_count, 1);
        assert_eq!(input.last_error, None);
    }

    #[test]
    fn receiver_swap_cancels_an_inflight_commit_even_if_mutation_count_changed() {
        let mut input = active();
        input.send("12", true).unwrap();
        press(&mut input, 0, 0);
        observe(&mut input, Some(KeypadSnapshot { receiver: 0x20000, ..sample(1) }));
        assert_eq!(input.completed_count, 0);
        assert!(input.queue.is_empty());
        assert_eq!(input.state, State::Idle);
        assert!(input.accepting(true));
    }

    #[test]
    fn digit_timeout_cancels_remaining_queue_to_avoid_partial_pin() {
        let mut input = active();
        input.command(&["send", "1234"], true).unwrap();
        press(&mut input, 0, 0);
        for _ in 0..TIMEOUT {
            observe(&mut input, Some(sample(0)));
        }
        assert_eq!(input.timeout_count, 1);
        assert_eq!(input.completed_count, 0);
        assert!(input.queue.is_empty());
        assert_eq!(input.state, State::ReleaseTick);
        assert_eq!(input.last_error, Some(InputError::Commit("commit timeout (queue cancelled)")));
    }

    #[test]
    fn failed_action_invoke_rolls_back_all_selection_fields() {
        let mut writes = Vec::new();
        let err = inject_with(
            sample(0),
            10,
            |addr, v| {
                writes.push((addr, v));
                true
            },
            || false,
        )
        .unwrap_err();
        assert_eq!(err, "action injection failed");
        assert_eq!(
            writes,
            [
                (0x78, 10),
                (0x10, 1),
                (0x14, 3),
                (0x14, 0),
                (0x10, 0),
                (0x78, 0),
            ]
        );
    }

    #[test]
    fn changed_or_lost_receiver_discards_pending_work() {
        let mut changed = sample(3);
        changed.owner.k = 0x50000;
        for next in [None, Some(changed)] {
            let mut input = active();
            input.send("123", true).unwrap();
            press(&mut input, 0, 0);
            observe(&mut input, next);
            assert_eq!(input.state, State::Idle);
            assert_eq!(input.accepting(true), next.is_some());
            assert!(input.queue.is_empty());
            assert_eq!(input.completed_count, 0);
        }
    }

    #[test]
    fn sequences_are_atomic_and_overflow_never_leaks_to_the_title() {
        let mut input = active();
        for invalid in ["", "1b", "99bsx", "é", "123enter"] {
            assert!(input.send(invalid, true).is_err());
            assert!(input.queue.is_empty());
        }
        input.send(&"1".repeat(CAPACITY - 1), true).unwrap();
        assert!(input.send("2bs", true).is_err());
        assert_eq!(input.queue.len(), CAPACITY - 1);
        input.send("bs", true).unwrap();
        assert_eq!(input.key_with_result(VK_NUMPAD0, true, 0, true, false), (true, false));
        assert_eq!(input.queue.len(), CAPACITY);
        assert_eq!(input.enqueued_count, CAPACITY as u64);
        assert_eq!(input.last_error, Some(InputError::Enqueue("queue full")));
    }

    #[test]
    fn partial_write_rolls_back_and_injection_failure_cancels_the_queue() {
        let mut input = active();
        input.send("00", true).unwrap();
        let mut writes = Vec::new();
        input.advance(Some(sample(0)), |s, value| {
            select(s, value, |addr, v| {
                writes.push((addr, v));
                addr != 0x14
            })
        });
        assert_eq!(
            writes,
            [(0x78, 10), (0x10, 1), (0x14, 3), (0x10, 0), (0x78, 0)]
        );
        assert_eq!(input.last_error, Some(InputError::Commit("selection write failed")));
        assert!(!input.accepting(true));
        assert!(input.queue.is_empty());
        assert_eq!(input.injected_count, 0);
        input.reset();
        assert_eq!(input.last_error, None);
    }

    #[test]
    fn diagnostics_only_report_the_tick_snapshot_and_counters() {
        let mut input = active();
        input.command(&["send", "07"], true).unwrap();
        press(&mut input, 2, 10);
        let status = input.command(&[], true).unwrap();
        assert_eq!(status, input.command(&["status"], true).unwrap());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&status).unwrap(),
            json!({
                "enabled":true, "active":true, "state":"WaitingCommit", "queue_len":1,
                "col":1,"row":3,"selected":10,"mut_cnt":2,"last_button_d8":0,"limit_len":4,
                "enqueued_count":2,"injected_count":1,"completed_count":0,"timeout_count":0,"last_error":null
            })
        );
        assert!(input.command(&["send"], true).is_err());
        assert!(input.command(&["disable", "extra"], true).is_err());
    }
}
